//! One task per chess game, as [`crate::game::runner`] is for a duel: feeds
//! the pure [`ChessGame`], wakes it at its deadlines, delivers its
//! messages, then stores the result and tells the hub.

use sqlx::PgPool;
use tokio::sync::mpsc;

use super::board::Color;
use super::game::ChessGame;
use super::store;
use crate::game::engine::Out;
use crate::game::hub::{HubCmd, MatchEvent};
use crate::game::protocol::ServerMsg;
use crate::game::rules::Mode;
use crate::game::runner::{Delivery, MatchCmd, persist, record_start, sleep_until};
use crate::game::{Clock, Outbox};
use crate::telemetry::names;

pub struct ChessRunner {
    pub game: ChessGame,
    /// White's, then Black's.
    pub outboxes: Vec<Option<Outbox>>,
    pub commands: mpsc::UnboundedReceiver<MatchCmd>,
    pub hub: mpsc::Sender<HubCmd>,
    pub db: PgPool,
    pub clock: Clock,
}

impl ChessRunner {
    pub async fn run(self) {
        let ChessRunner {
            mut game,
            outboxes,
            mut commands,
            hub,
            db,
            clock,
        } = self;
        let mode = Mode::Chess.key();
        let mut delivery = Delivery::new(outboxes);
        metrics::counter!(names::GAME_MATCHES_STARTED_TOTAL, "mode" => mode).increment(1);
        metrics::gauge!(names::GAME_MATCHES_LIVE).increment(1.0);
        let now = clock.now_ms();
        delivery.send(
            [Color::White, Color::Black]
                .map(|color| Out::To(color.seat(), game.start_message(color, false, now)))
                .into(),
        );
        record_start(&db, store::start_row(&game));

        let end = loop {
            if let Some(end) = game.result() {
                break end;
            }
            let deadline = game.next_deadline().map(|ms| clock.instant_at(ms));
            tokio::select! {
                command = commands.recv() => {
                    let now = clock.now_ms();
                    let out = match command {
                        Some(MatchCmd::Chess { seat, action }) => game
                            .act(Color::of_seat(seat), action, now)
                            .unwrap_or_else(|(code, message)| {
                                vec![Out::To(seat, ServerMsg::error(code, message))]
                            }),
                        Some(MatchCmd::Disconnected { seat }) => {
                            attach(&mut delivery, seat, None);
                            game.disconnect(Color::of_seat(seat), now)
                        }
                        Some(MatchCmd::Reconnect { seat, outbox }) => {
                            attach(&mut delivery, seat, Some(outbox));
                            game.reconnect(Color::of_seat(seat), now)
                        }
                        // The hub sends these to duels only.
                        Some(MatchCmd::Answer { .. } | MatchCmd::Leave { .. }) => Vec::new(),
                        // The hub is gone: the process is stopping, and the
                        // games in progress are lost.
                        None => return,
                    };
                    delivery.send(out);
                }
                () = sleep_until(deadline) => game.tick(clock.now_ms()),
            }
        };

        let changes = persist(game.id, || store::finish(&db, &game, &end))
            .await
            .unwrap_or([None; 2]);
        metrics::gauge!(names::GAME_MATCHES_LIVE).decrement(1.0);
        metrics::counter!(names::GAME_MATCHES_ENDED_TOTAL,
            "mode" => mode, "end_reason" => end.end_reason().key())
        .increment(1);
        tracing::info!(match_id = %game.id, mode, reason = end.reason.key(),
            ranked = game.ranked, "chess game ended");
        // The hub first: a player who starts another game on receiving the
        // end is free by then.
        let _ = hub
            .send(HubCmd::Match(MatchEvent::Ended { match_id: game.id }))
            .await;
        // Whoever came back while the result was being written.
        while let Ok(command) = commands.try_recv() {
            match command {
                MatchCmd::Reconnect { seat, outbox } => attach(&mut delivery, seat, Some(outbox)),
                MatchCmd::Disconnected { seat } => attach(&mut delivery, seat, None),
                _ => {}
            }
        }
        delivery.send(
            game.end_message(changes)
                .map(Out::All)
                .into_iter()
                .collect(),
        );
    }
}

fn attach(delivery: &mut Delivery, seat: usize, outbox: Option<Outbox>) {
    if let Some(slot) = delivery.active.get_mut(seat) {
        *slot = outbox;
    }
}
