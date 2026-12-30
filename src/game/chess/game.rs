//! A chess game as a pure state machine (`chess-protocol.md` §4): the
//! caller passes the time (Unix ms), delivers the messages and stores the
//! result.

use std::sync::Arc;

use uuid::Uuid;

use super::board::{Color, Ending, Move, Placement, Position};
use super::{ChessSettings, TimeControl, millis};
use crate::game::Player;
use crate::game::engine::Out;
use crate::game::protocol::{
    ChessEnd, ChessPlayer, ChessRatings, ChessReason, ChessStart, EndReason, ErrorCode, ServerMsg,
};
use crate::game::ranking::Outcome;
use crate::game::store::RatingChange;

/// Plies without a capture or a pawn move that end the game.
const FIFTY_MOVES: u32 = 100;

/// A refused action: the `error` to send.
pub type Refusal = (ErrorCode, &'static str);

/// What a player asks of their game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Move { ply: usize, uci: String },
    Resign,
    OfferDraw,
    AcceptDraw,
    DeclineDraw,
}

pub struct Setup {
    pub id: Uuid,
    pub ranked: bool,
    pub clock: TimeControl,
    pub created_at: i64,
    /// White, then Black, with the rating shown (ranked games only).
    pub seats: [(Arc<Player>, Option<i32>); 2],
}

#[derive(Debug, Clone)]
pub struct Seat {
    pub player: Arc<Player>,
    pub rating: Option<i32>,
    /// On the clock when the turn began.
    remaining: i64,
    /// Disconnected: when the game is lost.
    grace_until: Option<i64>,
    /// Own moves played when the last draw offer was made.
    offered_after: Option<usize>,
}

/// How a game ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Final {
    /// `None` for a draw, and for an aborted game.
    pub winner: Option<Color>,
    pub reason: ChessReason,
    pub ended_at: i64,
}

impl Final {
    /// The reason in the terms of `game.matches.end_reason`.
    pub fn end_reason(&self) -> EndReason {
        match self.reason {
            ChessReason::Timeout => EndReason::Timeout,
            ChessReason::Resign | ChessReason::Abandon => EndReason::Forfeit,
            ChessReason::Aborted => EndReason::Void,
            ChessReason::Checkmate
            | ChessReason::Stalemate
            | ChessReason::Repetition
            | ChessReason::FiftyMoves
            | ChessReason::Insufficient
            | ChessReason::Agreement => EndReason::Completed,
        }
    }

    /// `white`, `black` or `draw`; `None` for an aborted game.
    pub fn result(&self) -> Option<&'static str> {
        match self.winner {
            _ if self.reason == ChessReason::Aborted => None,
            Some(color) => Some(color.key()),
            None => Some("draw"),
        }
    }

    pub fn outcome(&self, color: Color) -> Outcome {
        match self.winner {
            None => Outcome::Draw,
            Some(winner) if winner == color => Outcome::Win,
            Some(_) => Outcome::Loss,
        }
    }
}

pub struct ChessGame {
    pub id: Uuid,
    /// Ranked at creation; an aborted game does not count.
    pub ranked: bool,
    pub clock: TimeControl,
    pub created_at: i64,
    seats: [Seat; 2],
    position: Position,
    /// Placements since the last capture or pawn move, the current one
    /// included: none before can come back.
    seen: Vec<Placement>,
    /// UCI.
    moves: Vec<String>,
    /// When the side to move got the turn.
    turn_began: i64,
    draw_offer: Option<Color>,
    first_move_ms: i64,
    grace_ms: i64,
    end: Option<Final>,
}

impl ChessGame {
    pub fn new(setup: Setup, settings: &ChessSettings) -> Self {
        let initial = settings
            .initial
            .map_or(i64::from(setup.clock.initial) * 1000, millis);
        let position = Position::default();
        Self {
            id: setup.id,
            ranked: setup.ranked,
            clock: setup.clock,
            created_at: setup.created_at,
            seats: setup.seats.map(|(player, rating)| Seat {
                player,
                rating,
                remaining: initial,
                grace_until: None,
                offered_after: None,
            }),
            seen: vec![position.placement().clone()],
            position,
            moves: Vec::new(),
            turn_began: setup.created_at,
            draw_offer: None,
            first_move_ms: millis(settings.first_move),
            grace_ms: millis(settings.grace),
            end: None,
        }
    }

    pub fn seats(&self) -> &[Seat; 2] {
        &self.seats
    }

    pub fn result(&self) -> Option<Final> {
        self.end
    }

    /// The moves, separated by spaces.
    pub fn moves_text(&self) -> String {
        self.moves.join(" ")
    }

    pub fn fen(&self) -> String {
        self.position.fen()
    }

    fn turn(&self) -> Color {
        self.position.turn()
    }

    fn seat(&self, color: Color) -> &Seat {
        &self.seats[color.seat()]
    }

    fn seat_mut(&mut self, color: Color) -> &mut Seat {
        &mut self.seats[color.seat()]
    }

    /// What is left on the clock of `color` at `now`. The clocks start with
    /// White's first move, and stop at the end.
    fn remaining(&self, color: Color, now: i64) -> i64 {
        let left = self.seat(color).remaining;
        if self.moves.is_empty() || color != self.turn() {
            return left;
        }
        let now = self.end.map_or(now, |e| e.ended_at);
        (left - (now - self.turn_began).max(0)).max(0)
    }

    /// `chess.game.start` for `color`.
    pub fn start_message(&self, color: Color, resumed: bool, now: i64) -> ServerMsg {
        let player = |color| {
            let seat = self.seat(color);
            ChessPlayer {
                name: seat.player.name.clone(),
                user_id: seat.player.user_id().map(|id| id.to_string()),
                guest: seat.player.is_guest(),
                rating: seat.rating,
            }
        };
        ServerMsg::ChessGameStart(ChessStart {
            game_id: self.id.to_string(),
            ranked: self.ranked,
            clock: self.clock,
            color,
            white: player(Color::White),
            black: player(Color::Black),
            fen: self.fen(),
            moves: self.moves.clone(),
            ply: self.moves.len(),
            white_ms: self.remaining(Color::White, now),
            black_ms: self.remaining(Color::Black, now),
            draw_offer: self.draw_offer,
            server_time: now,
            resumed,
        })
    }

    /// `chess.game.end`, once the game is over.
    pub fn end_message(&self, changes: [Option<RatingChange>; 2]) -> Option<ServerMsg> {
        let end = self.end?;
        let [white, black] = changes;
        Some(ServerMsg::ChessGameEnd(ChessEnd {
            game_id: self.id.to_string(),
            result: end.result(),
            reason: end.reason,
            ranked: self.ranked && end.reason != ChessReason::Aborted,
            white_ms: self.remaining(Color::White, end.ended_at),
            black_ms: self.remaining(Color::Black, end.ended_at),
            ratings: white
                .zip(black)
                .map(|(white, black)| ChessRatings { white, black }),
        }))
    }

    /// The first thing that will happen if nobody acts, and when.
    fn next_event(&self) -> Option<Final> {
        if self.end.is_some() {
            return None;
        }
        let turn = self.turn();
        // Black's clock runs for the first reply, but no clock is that short.
        let mut next = if self.moves.len() < 2 {
            Final {
                winner: None,
                reason: ChessReason::Aborted,
                ended_at: self.turn_began + self.first_move_ms,
            }
        } else {
            self.flag_fall()
        };
        for color in [turn, turn.other()] {
            if let Some(at) = self.seat(color).grace_until
                && at < next.ended_at
            {
                next = Final {
                    winner: Some(color.other()),
                    reason: ChessReason::Abandon,
                    ended_at: at,
                };
            }
        }
        Some(next)
    }

    /// The side to move runs out of time: a loss, or a draw when the
    /// opponent cannot mate.
    fn flag_fall(&self) -> Final {
        let turn = self.turn();
        Final {
            winner: Some(turn.other()).filter(|c| self.position.can_mate(*c)),
            reason: ChessReason::Timeout,
            ended_at: self.turn_began + self.seat(turn).remaining,
        }
    }

    pub fn next_deadline(&self) -> Option<i64> {
        self.next_event().map(|e| e.ended_at)
    }

    /// Ends the game if its time has come.
    pub fn tick(&mut self, now: i64) {
        if let Some(event) = self.next_event()
            && event.ended_at <= now
        {
            self.end = Some(event);
        }
    }

    fn finish(&mut self, winner: Option<Color>, reason: ChessReason, now: i64) {
        self.end = Some(Final {
            winner,
            reason,
            ended_at: now,
        });
    }

    /// `color` acts at `now`. A game that ended in the meantime answers
    /// nothing: `chess.game.end` follows.
    pub fn act(&mut self, color: Color, action: Action, now: i64) -> Result<Vec<Out>, Refusal> {
        self.tick(now);
        if self.end.is_some() {
            return Ok(Vec::new());
        }
        match action {
            Action::Move { ply, uci } => self.play(color, ply, &uci, now),
            Action::Resign => {
                self.finish(Some(color.other()), ChessReason::Resign, now);
                Ok(Vec::new())
            }
            Action::OfferDraw => self.offer_draw(color, now),
            Action::AcceptDraw => {
                self.pending_offer(color)?;
                self.finish(None, ChessReason::Agreement, now);
                Ok(Vec::new())
            }
            Action::DeclineDraw => {
                self.pending_offer(color)?;
                Ok(self.decline_draw(color).into_iter().collect())
            }
        }
    }

    fn play(&mut self, color: Color, ply: usize, uci: &str, now: i64) -> Result<Vec<Out>, Refusal> {
        if color != self.turn() {
            return Err((ErrorCode::IllegalMove, "It is not your turn."));
        }
        if ply != self.moves.len() {
            return Err((ErrorCode::IllegalMove, "`ply` is not the current one."));
        }
        let m = Move::from_uci(uci)
            .filter(|m| self.position.is_legal(*m))
            .ok_or((ErrorCode::IllegalMove, "This move is not legal."))?;

        let left = self.remaining(color, now) + i64::from(self.clock.increment) * 1000;
        self.seat_mut(color).remaining = left;
        self.turn_began = now;
        let san = self.position.san(m);
        self.position = self.position.play(m);
        if self.position.halfmove() == 0 {
            self.seen.clear();
        }
        self.seen.push(self.position.placement().clone());
        self.moves.push(m.to_string());

        let mut out: Vec<Out> = self.decline_draw(color).into_iter().collect();
        out.push(Out::All(ServerMsg::ChessMoved {
            game_id: self.id.to_string(),
            ply: self.moves.len(),
            mv: m.to_string(),
            san,
            fen: self.fen(),
            white_ms: self.remaining(Color::White, now),
            black_ms: self.remaining(Color::Black, now),
            server_time: now,
        }));
        self.check_end(color, now);
        Ok(out)
    }

    /// The endings of the board, after a move of `mover`.
    fn check_end(&mut self, mover: Color, now: i64) {
        let current = self.position.placement();
        let (winner, reason) = match self.position.ending() {
            Some(Ending::Checkmate) => (Some(mover), ChessReason::Checkmate),
            Some(Ending::Stalemate) => (None, ChessReason::Stalemate),
            Some(Ending::Insufficient) => (None, ChessReason::Insufficient),
            None if self.seen.iter().filter(|p| *p == current).count() >= 3 => {
                (None, ChessReason::Repetition)
            }
            None if self.position.halfmove() >= FIFTY_MOVES => (None, ChessReason::FiftyMoves),
            None => return,
        };
        self.finish(winner, reason, now);
    }

    fn own_moves(&self, color: Color) -> usize {
        (self.moves.len() + 1 - color.seat()) / 2
    }

    fn offer_draw(&mut self, color: Color, now: i64) -> Result<Vec<Out>, Refusal> {
        // Both want it.
        if self.draw_offer == Some(color.other()) {
            self.finish(None, ChessReason::Agreement, now);
            return Ok(Vec::new());
        }
        let played = self.own_moves(color);
        if self.seat(color).offered_after == Some(played) {
            return Err((
                ErrorCode::NotAllowed,
                "Play a move before you offer a draw again.",
            ));
        }
        self.seat_mut(color).offered_after = Some(played);
        self.draw_offer = Some(color);
        Ok(vec![Out::All(ServerMsg::ChessDrawOffered {
            game_id: self.id.to_string(),
            by: color,
        })])
    }

    /// Checks that the opponent of `color` offers a draw.
    fn pending_offer(&self, color: Color) -> Result<(), Refusal> {
        if self.draw_offer == Some(color.other()) {
            Ok(())
        } else {
            Err((ErrorCode::NotAllowed, "Your opponent offers no draw."))
        }
    }

    /// `color` turns down the offer of the opponent, if there is one.
    fn decline_draw(&mut self, color: Color) -> Option<Out> {
        self.draw_offer.take_if(|by| *by == color.other())?;
        Some(Out::All(ServerMsg::ChessDrawDeclined {
            game_id: self.id.to_string(),
        }))
    }

    pub fn disconnect(&mut self, color: Color, now: i64) -> Vec<Out> {
        self.tick(now);
        if self.end.is_some() {
            return Vec::new();
        }
        let until = now + self.grace_ms;
        self.seat_mut(color).grace_until = Some(until);
        vec![Out::Others(color.seat(), self.disconnected(color, until))]
    }

    fn disconnected(&self, color: Color, grace_until: i64) -> ServerMsg {
        ServerMsg::ChessPlayerDisconnected {
            game_id: self.id.to_string(),
            color,
            grace_until,
        }
    }

    /// `color` is back (or replaced its session): the game as it stands,
    /// and whether the opponent is away.
    pub fn reconnect(&mut self, color: Color, now: i64) -> Vec<Out> {
        self.tick(now);
        if self.end.is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.seat_mut(color).grace_until.take().is_some() {
            out.push(Out::Others(
                color.seat(),
                ServerMsg::ChessPlayerReconnected {
                    game_id: self.id.to_string(),
                    color,
                },
            ));
        }
        out.push(Out::To(color.seat(), self.start_message(color, true, now)));
        if let Some(until) = self.seat(color.other()).grace_until {
            out.push(Out::To(
                color.seat(),
                self.disconnected(color.other(), until),
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flash::Lang;
    use crate::game::PlayerId;
    use Color::{Black, White};

    const T0: i64 = 1_800_000_000_000;

    fn game(initial: u32, increment: u32) -> ChessGame {
        let seat = |id: i64| {
            let player = Player {
                id: PlayerId::Account(id),
                name: format!("p{id}"),
                lang: Lang::Fr,
            };
            (Arc::new(player), Some(1500))
        };
        ChessGame::new(
            Setup {
                id: Uuid::now_v7(),
                ranked: true,
                clock: TimeControl { initial, increment },
                created_at: T0,
                seats: [seat(1), seat(2)],
            },
            &ChessSettings::default(),
        )
    }

    fn from_fen(fen: &str) -> ChessGame {
        let mut g = game(60, 0);
        g.position = Position::from_fen(fen).expect("a valid FEN");
        g.seen = vec![g.position.placement().clone()];
        // Past the first moves.
        g.moves = vec!["-".to_owned(); 2 + g.position.turn().seat()];
        g
    }

    fn play(g: &mut ChessGame, uci: &str, now: i64) -> Result<Vec<Out>, Refusal> {
        let action = Action::Move {
            ply: g.moves.len(),
            uci: uci.to_owned(),
        };
        g.act(g.turn(), action, now)
    }

    fn play_all(g: &mut ChessGame, moves: &str, now: i64) {
        for m in moves.split_whitespace() {
            assert!(play(g, m, now).is_ok(), "{m}");
        }
    }

    fn ended(g: &ChessGame) -> Option<(Option<Color>, ChessReason)> {
        g.result().map(|e| (e.winner, e.reason))
    }

    fn clocks(g: &ChessGame, now: i64) -> (i64, i64) {
        (g.remaining(White, now), g.remaining(Black, now))
    }

    #[test]
    fn clocks_start_with_the_first_move_and_add_the_increment() {
        let mut g = game(180, 2);
        assert_eq!(clocks(&g, T0 + 20_000), (180_000, 180_000));
        play_all(&mut g, "e2e4", T0 + 20_000);
        assert_eq!(clocks(&g, T0 + 20_000), (182_000, 180_000));
        assert_eq!(clocks(&g, T0 + 25_000), (182_000, 175_000));
        play_all(&mut g, "e7e5", T0 + 25_000);
        assert_eq!(clocks(&g, T0 + 26_000), (181_000, 177_000));
    }

    #[test]
    fn a_game_without_first_moves_is_aborted() {
        let mut g = game(60, 0);
        assert_eq!(g.next_deadline(), Some(T0 + 30_000));
        g.tick(T0 + 29_999);
        assert_eq!(ended(&g), None);
        g.tick(T0 + 30_000);
        assert_eq!(ended(&g), Some((None, ChessReason::Aborted)));
        let end = g.result().expect("over");
        assert_eq!(end.result(), None);
        assert_eq!(end.end_reason(), EndReason::Void);

        let mut g = game(60, 0);
        play_all(&mut g, "e2e4", T0 + 10_000);
        assert_eq!(g.next_deadline(), Some(T0 + 40_000));
        g.tick(T0 + 40_000);
        assert_eq!(ended(&g), Some((None, ChessReason::Aborted)));
    }

    #[test]
    fn a_late_move_loses_on_time() {
        let mut g = game(60, 0);
        play_all(&mut g, "e2e4 e7e5", T0);
        assert_eq!(g.next_deadline(), Some(T0 + 60_000));
        assert_eq!(play(&mut g, "g1f3", T0 + 60_000), Ok(Vec::new()));
        assert_eq!(ended(&g), Some((Some(Black), ChessReason::Timeout)));
        assert_eq!(clocks(&g, T0 + 99_000), (0, 60_000));
    }

    #[test]
    fn a_flag_fall_is_a_draw_when_the_opponent_cannot_mate() {
        for (fen, winner) in [
            ("4k3/8/8/8/8/8/8/3QK3 w - - 0 1", None),
            ("3nk3/8/8/8/8/8/8/3QK3 w - - 0 1", None),
            ("3bk3/8/8/8/8/8/8/3QK3 w - - 0 1", None),
            ("4k3/7p/8/8/8/8/8/3QK3 w - - 0 1", Some(Black)),
            ("4k3/8/8/8/8/8/8/3QK3 b - - 0 1", Some(White)),
        ] {
            let mut g = from_fen(fen);
            g.tick(T0 + 60_000);
            assert_eq!(ended(&g), Some((winner, ChessReason::Timeout)), "{fen}");
        }
    }

    #[test]
    fn stale_or_illegal_moves_are_refused() {
        let mut g = game(60, 0);
        let refused = |r: Result<Vec<Out>, Refusal>| r.map_err(|e| e.0);
        let mv = |ply, uci: &str| Action::Move {
            ply,
            uci: uci.to_owned(),
        };
        assert_eq!(
            refused(g.act(Black, mv(0, "e7e5"), T0)),
            Err(ErrorCode::IllegalMove)
        );
        assert_eq!(
            refused(g.act(White, mv(1, "e2e4"), T0)),
            Err(ErrorCode::IllegalMove)
        );
        for bad in ["e2e5", "", "castle", "e7e5"] {
            assert_eq!(
                refused(g.act(White, mv(0, bad), T0)),
                Err(ErrorCode::IllegalMove),
                "{bad}"
            );
        }
        assert!(g.moves.is_empty());
    }

    #[test]
    fn the_board_ends_the_game() {
        let mut g = game(60, 0);
        play_all(&mut g, "f2f3 e7e5 g2g4 d8h4", T0);
        assert_eq!(ended(&g), Some((Some(Black), ChessReason::Checkmate)));

        let mut g = game(60, 0);
        play_all(&mut g, "g1f3 g8f6 f3g1 f6g8 g1f3 g8f6 f3g1", T0);
        assert_eq!(ended(&g), None);
        play_all(&mut g, "f6g8", T0);
        assert_eq!(ended(&g), Some((None, ChessReason::Repetition)));

        for (fen, m, winner, reason) in [
            (
                "7k/8/6K1/8/8/5Q2/8/8 w - - 0 1",
                "f3f7",
                None,
                ChessReason::Stalemate,
            ),
            (
                "7k/8/8/8/8/8/1r6/K7 w - - 0 1",
                "a1b2",
                None,
                ChessReason::Insufficient,
            ),
            (
                "6k1/8/8/8/8/8/7R/K7 w - - 99 80",
                "a1b1",
                None,
                ChessReason::FiftyMoves,
            ),
            // Mate on the hundredth ply is still mate.
            (
                "7k/8/6K1/8/8/8/8/R7 w - - 99 80",
                "a1a8",
                Some(White),
                ChessReason::Checkmate,
            ),
        ] {
            let mut g = from_fen(fen);
            play_all(&mut g, m, T0);
            assert_eq!(ended(&g), Some((winner, reason)), "{fen}");
        }
        let mut g = from_fen("6k1/8/8/8/8/8/7R/K7 w - - 98 80");
        play_all(&mut g, "a1b1", T0);
        assert_eq!(ended(&g), None);
    }

    #[test]
    fn draw_offers() {
        let mut g = game(60, 0);
        play_all(&mut g, "e2e4 e7e5", T0);
        assert!(g.act(White, Action::AcceptDraw, T0).is_err(), "no offer");
        assert!(g.act(White, Action::OfferDraw, T0).is_ok());
        assert!(g.act(White, Action::AcceptDraw, T0).is_err(), "one's own");
        // It survives the offerer's move; the opponent's move declines it.
        play_all(&mut g, "g1f3", T0);
        assert_eq!(g.draw_offer, Some(White));
        let out = play(&mut g, "b8c6", T0).unwrap_or_default();
        assert!(
            matches!(out[0], Out::All(ServerMsg::ChessDrawDeclined { .. })),
            "{out:?}"
        );
        assert_eq!(g.draw_offer, None);

        // Again after a move, once.
        assert!(g.act(White, Action::OfferDraw, T0).is_ok());
        assert!(g.act(Black, Action::DeclineDraw, T0).is_ok());
        assert_eq!(
            g.act(White, Action::OfferDraw, T0).map_err(|e| e.0),
            Err(ErrorCode::NotAllowed)
        );
        // An offer that meets another one is an agreement.
        assert!(g.act(Black, Action::OfferDraw, T0).is_ok());
        assert!(g.act(White, Action::OfferDraw, T0).is_ok());
        assert_eq!(ended(&g), Some((None, ChessReason::Agreement)));
    }

    #[test]
    fn a_player_gone_too_long_loses() {
        let mut g = game(300, 0);
        play_all(&mut g, "e2e4 e7e5", T0);
        g.disconnect(Black, T0 + 1_000);
        g.disconnect(White, T0 + 2_000);
        let out = g.reconnect(White, T0 + 3_000);
        assert_eq!(out.len(), 3, "back, the game, the opponent away: {out:?}");
        assert_eq!(g.next_deadline(), Some(T0 + 61_000));
        g.tick(T0 + 61_000);
        assert_eq!(ended(&g), Some((Some(White), ChessReason::Abandon)));
        assert_eq!(g.result().map(|e| e.end_reason()), Some(EndReason::Forfeit));
    }

    #[test]
    fn resigning_loses() {
        let mut g = game(60, 0);
        assert!(g.act(White, Action::Resign, T0).is_ok());
        assert_eq!(ended(&g), Some((Some(Black), ChessReason::Resign)));
        let end = g.result().expect("over");
        assert_eq!(end.outcome(White), Outcome::Loss);
        assert_eq!(end.outcome(Black), Outcome::Win);
        // Nothing more happens.
        assert_eq!(g.act(Black, Action::Resign, T0), Ok(Vec::new()));
        assert_eq!(ended(&g), Some((Some(Black), ChessReason::Resign)));
    }
}
