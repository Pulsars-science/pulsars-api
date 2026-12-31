//! Blackjack with several players: the tables, in memory.
//!
//! A table has five seats facing one dealer. Several tables run at each
//! level (`blackjack::TABLES`): a player joining a level sits at the fullest
//! table with a free seat, or opens a new one. When fewer than three people
//! sit at a table, bots fill seats; they play basic strategy with pretend
//! money and never touch the ledger. A bot gives its seat to a person.
//!
//! A round: bets (15 s, or less once every person has bet), the deal, each
//! seat's turn (20 s for a person, who stands when the time runs out), the
//! dealer, the payouts, a short pause, and again. Everyone plays against the
//! dealer; the rules and payouts are those of `blackjack`.
//!
//! A person may split two first cards of the same value, once: the seat
//! then plays two hands, one after the other, each with the bet. Each gets
//! a second card and is played as usual (hit, stand, double), except split
//! aces, which get one card each and stop. A 21 on a split hand is not a
//! natural: it pays 1 to 1.
//!
//! Each table has its driver task (`drive`), which moves the round along
//! on a clock. Readers follow it by long polling on its `version`.
//!
//! The stakes go through the ledger (`routes::casino`): a person's hand is
//! a row of `game.casino_blackjack`, written when the bet is placed and
//! settled at the end of the round. If the API stops mid-round, the rows
//! left in play are refunded at the next start (`recover`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{Mutex, OnceCell, watch};
use uuid::Uuid;

use super::blackjack::{self, Action, Card, Outcome, Table};
use super::random_below;
use crate::db::brains;

pub const SEATS: usize = 5;
/// Below this many people at a table, bots fill seats.
pub const WITH_BOTS_UNDER: usize = 3;
pub const BETTING: Duration = Duration::from_secs(15);
pub const TURN: Duration = Duration::from_secs(20);
pub const RESULTS: Duration = Duration::from_secs(6);
/// A person who read the table within this time has it open.
pub const WATCHING: Duration = Duration::from_secs(15);
/// A person who has not looked at the table for this long leaves it.
pub const AWAY: Duration = Duration::from_secs(45);
/// A table with nobody at it closes after this long.
pub const EMPTY_FOR: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(200);

const BOT_NAMES: [&str; 10] = [
    "Curie", "Fermi", "Noether", "Hubble", "Lovelace", "Kepler", "Bohr", "Meitner", "Pascal",
    "Turing",
];

/// Who sits on a seat.
#[derive(Debug, Clone)]
pub enum Sitter {
    Person {
        user_id: i64,
        pseudo: String,
        /// Their profile picture, if they have one.
        avatar_url: Option<String>,
        seen: Instant,
        leaving: bool,
    },
    Bot {
        name: &'static str,
        /// Drawn at random when the bot sits: its pixel avatar.
        avatar_seed: u32,
        bet_at: Option<Instant>,
        act_at: Option<Instant>,
    },
}

/// A seat's part in the current round.
#[derive(Debug, Clone, Default)]
pub struct Play {
    pub bet: i64,
    /// The person's row in `game.casino_blackjack` (none for a bot).
    pub row: Option<Uuid>,
    pub cards: Vec<Card>,
    pub doubled: bool,
    pub done: bool,
    pub outcome: Option<Outcome>,
    pub payout: Option<i64>,
    /// The second hand, once the seat has split.
    pub split: Option<SplitHand>,
}

/// The second hand of a split: the same bet as the first.
#[derive(Debug, Clone, Default)]
pub struct SplitHand {
    pub cards: Vec<Card>,
    pub doubled: bool,
    pub done: bool,
    pub outcome: Option<Outcome>,
    pub payout: Option<i64>,
}

impl Play {
    /// The seat has nothing left to play: its hand, or both after a split.
    pub fn finished(&self) -> bool {
        self.done && self.split.as_ref().is_none_or(|s| s.done)
    }

    /// The hand being played: 0, or 1 for the second hand of a split.
    pub fn active(&self) -> usize {
        usize::from(self.done && self.split.is_some())
    }

    /// Everything staked on the seat: the bet, again for each double and
    /// for the split.
    pub fn staked(&self) -> i64 {
        let hand = |doubled: bool| if doubled { self.bet * 2 } else { self.bet };
        hand(self.doubled) + self.split.as_ref().map_or(0, |s| hand(s.doubled))
    }
}

#[derive(Debug, Clone)]
pub struct Seat {
    pub sitter: Sitter,
    pub play: Option<Play>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Betting,
    Playing,
    Results,
}

#[derive(Debug)]
pub struct TableState {
    pub id: Uuid,
    pub level: &'static Table,
    pub seats: [Option<Seat>; SEATS],
    pub phase: Phase,
    /// When the phase (or the current turn) ends.
    pub until: Instant,
    /// The seat whose turn it is, while `Playing`.
    pub turn: Option<usize>,
    pub dealer: Vec<Card>,
    pub shoe: Vec<Card>,
    pub version: u64,
    pub empty_since: Option<Instant>,
    pub closed: bool,
}

pub struct TableCtl {
    pub state: Mutex<TableState>,
    pub version: watch::Sender<u64>,
}

/// Every open table.
#[derive(Default)]
pub struct Salle {
    pub tables: std::sync::Mutex<HashMap<Uuid, Arc<TableCtl>>>,
    recovered: OnceCell<()>,
}

pub static SALLE: LazyLock<Salle> = LazyLock::new(Salle::default);

/// A ledger movement of the casino (nothing for 0).
pub async fn movement(
    db: &PgPool,
    user_id: i64,
    amount: i64,
    key: &str,
    details: serde_json::Value,
) -> Result<(), sqlx::Error> {
    let Ok(amount) = i32::try_from(amount) else {
        return Ok(());
    };
    let mut conn = db.acquire().await?;
    brains::credit(
        &mut conn,
        user_id,
        amount,
        "casino",
        key,
        details,
        Utc::now(),
    )
    .await?;
    Ok(())
}

impl Salle {
    /// Once per process: refunds the hands a previous process left in play.
    pub async fn recover(&self, db: &PgPool) -> Result<(), sqlx::Error> {
        self.recovered
            .get_or_try_init(|| async {
                // `staked` is written with each double and split; a hand
                // without it has only its bet on the table.
                let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
                    "SELECT id, user_id, coalesce((state->>'staked')::bigint, bet::bigint)
                       FROM game.casino_blackjack WHERE ended_at IS NULL",
                )
                .fetch_all(db)
                .await?;
                for (id, user_id, stake) in rows {
                    movement(db, user_id, stake, &format!("blackjack:{id}:rembourse"), json!({"game": "blackjack", "hand": id.to_string()})).await?;
                    sqlx::query(
                        "UPDATE game.casino_blackjack SET outcome = 'refund', payout = $2, ended_at = now() WHERE id = $1",
                    )
                    .bind(id)
                    .bind(i32::try_from(stake).unwrap_or(i32::MAX))
                    .execute(db)
                    .await?;
                }
                Ok(())
            })
            .await
            .map(|_| ())
    }

    pub fn get(&self, id: Uuid) -> Option<Arc<TableCtl>> {
        self.tables.lock().ok()?.get(&id).cloned()
    }

    fn all(&self) -> Vec<Arc<TableCtl>> {
        self.tables
            .lock()
            .map(|t| t.values().cloned().collect())
            .unwrap_or_default()
    }

    /// The table where `user_id` sits, if any.
    pub async fn seat_of(&self, user_id: i64) -> Option<(Uuid, &'static str)> {
        for ctl in self.all() {
            let st = ctl.state.lock().await;
            if !st.closed && st.person_seat(user_id).is_some() {
                return Some((st.id, st.level.slug));
            }
        }
        None
    }

    /// People and tables at each level, for the lobby.
    pub async fn counts(&self) -> HashMap<&'static str, (usize, usize)> {
        let mut counts: HashMap<&'static str, (usize, usize)> = HashMap::new();
        for ctl in self.all() {
            let st = ctl.state.lock().await;
            if st.closed {
                continue;
            }
            let entry = counts.entry(st.level.slug).or_default();
            entry.0 += 1;
            entry.1 += st.people();
        }
        counts
    }

    /// Seats `user_id` at a table of `level`: where they already sit, else
    /// the fullest table with a seat for a person, else a new one.
    pub async fn join(
        &self,
        db: &PgPool,
        level: &'static Table,
        user_id: i64,
        pseudo: &str,
        avatar_url: Option<String>,
    ) -> Uuid {
        if let Some((id, _)) = self.seat_of(user_id).await {
            return id;
        }
        let mut best: Option<(usize, Arc<TableCtl>)> = None;
        for ctl in self.all() {
            let st = ctl.state.lock().await;
            if st.closed || st.level.slug != level.slug {
                continue;
            }
            let people = st.people();
            if people < SEATS && best.as_ref().is_none_or(|(n, _)| people > *n) {
                best = Some((people, Arc::clone(&ctl)));
            }
        }
        let ctl = match best {
            Some((_, ctl)) => ctl,
            None => self.open(db, level),
        };
        let mut st = ctl.state.lock().await;
        st.seat_person(user_id, pseudo, avatar_url);
        if st.phase == Phase::Betting {
            st.bots_to_bet(Instant::now());
        }
        st.changed(&ctl.version);
        st.id
    }

    fn open(&self, db: &PgPool, level: &'static Table) -> Arc<TableCtl> {
        let id = Uuid::now_v7();
        let (version, _) = watch::channel(0);
        let ctl = Arc::new(TableCtl {
            state: Mutex::new(TableState {
                id,
                level,
                seats: Default::default(),
                phase: Phase::Betting,
                until: Instant::now() + BETTING,
                turn: None,
                dealer: Vec::new(),
                shoe: Vec::new(),
                version: 0,
                empty_since: None,
                closed: false,
            }),
            version,
        });
        if let Ok(mut tables) = self.tables.lock() {
            tables.insert(id, Arc::clone(&ctl));
        }
        tokio::spawn(drive(Arc::clone(&ctl), db.clone()));
        ctl
    }

    fn close(&self, id: Uuid) {
        if let Ok(mut tables) = self.tables.lock() {
            tables.remove(&id);
        }
    }
}

fn random_ms(from: u64, to: u64) -> Duration {
    let span = u32::try_from(to.saturating_sub(from))
        .unwrap_or(u32::MAX)
        .max(1);
    Duration::from_millis(from + u64::from(random_below(span).unwrap_or(0)))
}

/// What basic strategy plays with `cards` against the dealer's up card.
pub fn basic_strategy(cards: &[Card], up: Card) -> Action {
    let (total, soft) = blackjack::total(cards);
    let up = (u32::from(up % 13) + 1).min(10);
    let up = if up == 1 { 11 } else { up };
    if cards.len() == 2 && !soft && (total == 11 || (total == 10 && up <= 9)) {
        return Action::Double;
    }
    if soft {
        return if total <= 17 || (total == 18 && up >= 9) {
            Action::Hit
        } else {
            Action::Stand
        };
    }
    match total {
        0..=11 => Action::Hit,
        12 => {
            if (4..=6).contains(&up) {
                Action::Stand
            } else {
                Action::Hit
            }
        }
        13..=16 => {
            if up <= 6 {
                Action::Stand
            } else {
                Action::Hit
            }
        }
        _ => Action::Stand,
    }
}

impl TableState {
    pub fn people(&self) -> usize {
        self.seats
            .iter()
            .flatten()
            .filter(|s| matches!(s.sitter, Sitter::Person { .. }))
            .count()
    }

    /// Whether a person has the table open: they read it a moment ago
    /// (a reader comes back at least every `LONG_POLL`, 8 s).
    pub fn watched(&self, now: Instant) -> bool {
        self.seats.iter().flatten().any(|s| {
            matches!(s.sitter, Sitter::Person { seen, leaving: false, .. } if now.duration_since(seen) < WATCHING)
        })
    }

    pub fn person_seat(&self, user_id: i64) -> Option<usize> {
        self.seats.iter().position(|s| {
            matches!(s, Some(Seat { sitter: Sitter::Person { user_id: u, .. }, .. }) if *u == user_id)
        })
    }

    pub fn changed(&mut self, tx: &watch::Sender<u64>) {
        self.version += 1;
        tx.send_replace(self.version);
    }

    fn seat_person(&mut self, user_id: i64, pseudo: &str, avatar_url: Option<String>) {
        if self.person_seat(user_id).is_some() {
            return;
        }
        let person = Seat {
            sitter: Sitter::Person {
                user_id,
                pseudo: pseudo.to_owned(),
                avatar_url,
                seen: Instant::now(),
                leaving: false,
            },
            play: None,
        };
        // A free seat, else a bot's (its pretend hand just goes).
        let index = self.seats.iter().position(Option::is_none).or_else(|| {
            self.seats.iter().position(|s| {
                matches!(
                    s,
                    Some(Seat {
                        sitter: Sitter::Bot { .. },
                        ..
                    })
                )
            })
        });
        if let Some(i) = index {
            if self.turn == Some(i) {
                self.turn = None;
                self.until = Instant::now();
            }
            self.seats[i] = Some(person);
        }
    }

    /// Bots in or out, so that people + bots reach `WITH_BOTS_UNDER`.
    fn fill_with_bots(&mut self) {
        let people = self.people();
        let want = WITH_BOTS_UNDER.saturating_sub(people);
        let mut bots: Vec<usize> = (0..SEATS)
            .filter(|&i| {
                matches!(
                    self.seats[i],
                    Some(Seat {
                        sitter: Sitter::Bot { .. },
                        ..
                    })
                )
            })
            .collect();
        while bots.len() > want {
            if let Some(i) = bots.pop() {
                self.seats[i] = None;
            }
        }
        let used: Vec<&str> = self
            .seats
            .iter()
            .flatten()
            .filter_map(|s| match s.sitter {
                Sitter::Bot { name, .. } => Some(name),
                Sitter::Person { .. } => None,
            })
            .collect();
        let mut names: Vec<&'static str> = BOT_NAMES
            .iter()
            .copied()
            .filter(|n| !used.contains(n))
            .collect();
        while bots.len() < want {
            let Some(i) = self.seats.iter().position(Option::is_none) else {
                break;
            };
            let pick = random_below(u32::try_from(names.len()).unwrap_or(1)).unwrap_or(0) as usize;
            let name = if names.is_empty() {
                "Bot"
            } else {
                names.remove(pick.min(names.len() - 1))
            };
            self.seats[i] = Some(Seat {
                sitter: Sitter::Bot {
                    name,
                    avatar_seed: random_below(u32::MAX).unwrap_or(0),
                    bet_at: None,
                    act_at: None,
                },
                play: None,
            });
            bots.push(i);
        }
    }

    fn start_betting(&mut self, now: Instant) {
        // People who left or went away get up now that no hand is in play.
        for seat in &mut self.seats {
            if let Some(Seat {
                sitter: Sitter::Person { seen, leaving, .. },
                ..
            }) = seat
                && (*leaving || now.duration_since(*seen) > AWAY)
            {
                *seat = None;
            }
        }
        for seat in self.seats.iter_mut().flatten() {
            seat.play = None;
        }
        self.phase = Phase::Betting;
        self.until = now + BETTING;
        self.bots_to_bet(now);
        self.turn = None;
        self.dealer.clear();
    }

    /// While bets are open: bots in or out, and a moment to bet for each
    /// bot that has none.
    fn bots_to_bet(&mut self, now: Instant) {
        self.fill_with_bots();
        for seat in self.seats.iter_mut().flatten() {
            if let Sitter::Bot { bet_at, act_at, .. } = &mut seat.sitter
                && seat.play.is_none()
                && bet_at.is_none_or(|at| at < now)
            {
                *bet_at = Some(now + random_ms(1000, 5000));
                *act_at = None;
            }
        }
    }

    /// Bots still about to bet in this betting phase.
    fn bots_pending(&self, now: Instant) -> bool {
        self.seats.iter().flatten().any(|s| {
            s.play.is_none() && matches!(s.sitter, Sitter::Bot { bet_at: Some(at), .. } if at > now)
        })
    }

    fn bot_bet(&self) -> i64 {
        let min = self.level.min_bet;
        let max = self.level.max_bet.unwrap_or(min * 20);
        let steps = [1, 1, 2, 2, 5, 10];
        let pick = steps[random_below(steps.len() as u32).unwrap_or(0) as usize];
        (min * pick).min(max)
    }

    fn draw(&mut self) -> Card {
        if self.shoe.len() < 20 {
            self.shoe = blackjack::shoe(self.level.decks).unwrap_or_else(|| (0..52).collect());
        }
        self.shoe.pop().unwrap_or(0)
    }

    fn deal(&mut self, now: Instant) {
        self.shoe = blackjack::shoe(self.level.decks).unwrap_or_else(|| (0..52).collect());
        self.dealer.clear();
        let order: Vec<usize> = (0..SEATS).filter(|&i| self.bet_at(i)).collect();
        for _ in 0..2 {
            for &i in &order {
                let card = self.draw();
                if let Some(play) = self.seats[i].as_mut().and_then(|s| s.play.as_mut()) {
                    play.cards.push(card);
                }
            }
            let card = self.draw();
            self.dealer.push(card);
        }
        for &i in &order {
            if let Some(play) = self.seats[i].as_mut().and_then(|s| s.play.as_mut())
                && blackjack::total(&play.cards).0 == 21
            {
                play.done = true;
            }
        }
        self.phase = Phase::Playing;
        if blackjack::is_blackjack(&self.dealer) {
            self.turn = None;
            self.until = now;
        } else {
            self.next_turn(now, None);
        }
    }

    fn bet_at(&self, i: usize) -> bool {
        self.seats[i]
            .as_ref()
            .is_some_and(|s| s.play.as_ref().is_some_and(|p| p.bet > 0))
    }

    /// The next seat after `after` still to play, or the dealer.
    fn next_turn(&mut self, now: Instant, after: Option<usize>) {
        let start = after.map_or(0, |a| a + 1);
        self.turn = (start..SEATS).find(|&i| {
            self.seats[i]
                .as_ref()
                .is_some_and(|s| s.play.as_ref().is_some_and(|p| p.bet > 0 && !p.finished()))
        });
        match self.turn {
            Some(i) => {
                let is_bot = matches!(
                    self.seats[i],
                    Some(Seat {
                        sitter: Sitter::Bot { .. },
                        ..
                    })
                );
                if let Some(Seat {
                    sitter: Sitter::Bot { act_at, .. },
                    ..
                }) = &mut self.seats[i]
                {
                    *act_at = Some(now + random_ms(700, 1800));
                }
                self.until = now + if is_bot { Duration::from_secs(5) } else { TURN };
            }
            None => self.until = now,
        }
    }

    /// Plays `action` for the seat whose turn it is, on the hand it is
    /// playing. The caller has already debited a person's double or split.
    /// `false` if not open.
    pub fn act(&mut self, seat: usize, action: Action, now: Instant) -> bool {
        if !self.open_action(seat, action) {
            return false;
        }
        let draws = match action {
            Action::Stand => 0,
            Action::Hit | Action::Double => 1,
            Action::Split => 2,
        };
        let mut drawn = (0..draws)
            .map(|_| self.draw())
            .collect::<Vec<_>>()
            .into_iter();
        let Some(play) = self.seats[seat].as_mut().and_then(|s| s.play.as_mut()) else {
            return false;
        };
        let before = play.active();
        if action == Action::Split {
            let (Some(moved), Some(first), Some(second)) =
                (play.cards.pop(), drawn.next(), drawn.next())
            else {
                return false;
            };
            // Split aces get one card each, and that is all.
            let aces = moved % 13 == 0;
            play.cards.push(first);
            play.done = aces || blackjack::total(&play.cards).0 == 21;
            let cards = vec![moved, second];
            play.split = Some(SplitHand {
                done: aces || blackjack::total(&cards).0 == 21,
                cards,
                ..SplitHand::default()
            });
        } else {
            let (cards, doubled, done) = match play.split.as_mut().filter(|_| before == 1) {
                Some(s) => (&mut s.cards, &mut s.doubled, &mut s.done),
                None => (&mut play.cards, &mut play.doubled, &mut play.done),
            };
            cards.extend(drawn);
            match action {
                Action::Hit => *done = blackjack::total(cards).0 >= 21,
                Action::Double => {
                    *doubled = true;
                    *done = true;
                }
                Action::Stand | Action::Split => *done = true,
            }
        }
        let (finished, moved_on) = (
            play.finished(),
            action == Action::Split || play.active() != before,
        );
        if finished {
            self.next_turn(now, Some(seat));
        } else if moved_on {
            // A new hand to play: its own time.
            self.until = now + TURN;
        }
        true
    }

    /// Whether `action` is open to `seat` now, on the hand it is playing.
    pub fn open_action(&self, seat: usize, action: Action) -> bool {
        if self.phase != Phase::Playing || self.turn != Some(seat) {
            return false;
        }
        let Some(play) = self.seats[seat].as_ref().and_then(|s| s.play.as_ref()) else {
            return false;
        };
        let (cards, doubled) = match play.split.as_ref().filter(|_| play.active() == 1) {
            Some(s) => (&s.cards, s.doubled),
            None => (&play.cards, play.doubled),
        };
        match action {
            Action::Hit | Action::Stand => true,
            Action::Double => cards.len() == 2 && !doubled,
            // Once, on the two cards dealt.
            Action::Split => {
                play.split.is_none()
                    && matches!(play.cards[..], [a, b] if blackjack::same_value(a, b))
            }
        }
    }

    /// The dealer draws, every hand is settled. Returns the people's results
    /// to write.
    fn settle(&mut self) -> Vec<Settled> {
        let standing = |cards: &[Card]| blackjack::total(cards).0 <= 21;
        let anyone_standing = self
            .seats
            .iter()
            .flatten()
            .filter_map(|s| s.play.as_ref())
            .any(|p| {
                p.bet > 0
                    && (standing(&p.cards) || p.split.as_ref().is_some_and(|s| standing(&s.cards)))
            });
        if anyone_standing && !blackjack::is_blackjack(&self.dealer) {
            while blackjack::total(&self.dealer).0 < 17 {
                let card = self.draw();
                self.dealer.push(card);
            }
        }
        let dealer = blackjack::total(&self.dealer).0;
        let dealer_bj = blackjack::is_blackjack(&self.dealer);
        // One hand against the dealer: how it ends, and what it gives back.
        // `natural`: two cards making 21 count as a blackjack (not after a
        // split).
        let judge = |cards: &[Card], stake: i64, natural: bool| {
            let player = blackjack::total(cards).0;
            let natural = natural && blackjack::is_blackjack(cards);
            let outcome = if player > 21 {
                Outcome::Bust
            } else if natural && dealer_bj {
                Outcome::Push
            } else if natural {
                Outcome::Blackjack
            } else if dealer_bj {
                Outcome::Lose
            } else if dealer > 21 || player > dealer {
                Outcome::Win
            } else if player == dealer {
                Outcome::Push
            } else {
                Outcome::Lose
            };
            let payout = match outcome {
                Outcome::Blackjack => stake + stake * 3 / 2,
                Outcome::Win => stake * 2,
                Outcome::Push => stake,
                Outcome::Lose | Outcome::Bust => 0,
            };
            (outcome, payout)
        };
        let mut out = Vec::new();
        for seat in self.seats.iter_mut().flatten() {
            let Some(play) = seat.play.as_mut() else {
                continue;
            };
            if play.bet == 0 {
                continue;
            }
            let stake = |doubled: bool| if doubled { play.bet * 2 } else { play.bet };
            let (outcome, payout) = judge(
                &play.cards,
                stake(play.doubled),
                !play.doubled && play.split.is_none(),
            );
            let second = play
                .split
                .as_ref()
                .map(|s| judge(&s.cards, stake(s.doubled), false));
            play.outcome = Some(outcome);
            play.payout = Some(payout);
            play.done = true;
            if let (Some(s), Some((outcome, payout))) = (play.split.as_mut(), second) {
                s.outcome = Some(outcome);
                s.payout = Some(payout);
                s.done = true;
            }
            if let (Sitter::Person { user_id, .. }, Some(row)) = (&seat.sitter, play.row) {
                let total = payout + second.map_or(0, |(_, p)| p);
                // The row has one outcome: after a split, what the two
                // hands come to together.
                let overall = match (second, total.cmp(&play.staked())) {
                    (None, _) => outcome,
                    (Some(_), std::cmp::Ordering::Greater) => Outcome::Win,
                    (Some(_), std::cmp::Ordering::Equal) => Outcome::Push,
                    (Some(_), std::cmp::Ordering::Less) => Outcome::Lose,
                };
                let mut state = json!({"player": play.cards, "dealer": self.dealer, "doubled": play.doubled, "staked": play.staked()});
                if let (Some(s), Some((outcome, payout))) = (play.split.as_ref(), second) {
                    state["split"] = json!({"player": s.cards, "doubled": s.doubled, "outcome": outcome_code(outcome), "payout": payout});
                    state["outcome"] = json!(outcome_code(outcome_first(play)));
                }
                out.push(Settled {
                    user_id: *user_id,
                    row,
                    payout: total,
                    outcome: overall,
                    state,
                });
            }
        }
        self.phase = Phase::Results;
        self.turn = None;
        out
    }
}

/// The first hand's own outcome, once settled.
fn outcome_first(play: &Play) -> Outcome {
    play.outcome.unwrap_or(Outcome::Lose)
}

pub struct Settled {
    pub user_id: i64,
    pub row: Uuid,
    pub payout: i64,
    pub outcome: Outcome,
    pub state: serde_json::Value,
}

pub fn outcome_code(o: Outcome) -> &'static str {
    match o {
        Outcome::Blackjack => "blackjack",
        Outcome::Win => "win",
        Outcome::Push => "push",
        Outcome::Lose => "lose",
        Outcome::Bust => "bust",
    }
}

async fn write_settled(db: &PgPool, settled: Vec<Settled>) {
    for s in settled {
        let result = async {
            sqlx::query(
                "UPDATE game.casino_blackjack SET state = $2, outcome = $3, payout = $4, ended_at = now()
                  WHERE id = $1 AND ended_at IS NULL",
            )
            .bind(s.row)
            .bind(sqlx::types::Json(&s.state))
            .bind(outcome_code(s.outcome))
            .bind(i32::try_from(s.payout).unwrap_or(i32::MAX))
            .execute(db)
            .await?;
            movement(
                db,
                s.user_id,
                s.payout,
                &format!("blackjack:{}:gain", s.row),
                json!({"game": "blackjack", "hand": s.row.to_string(), "outcome": outcome_code(s.outcome)}),
            )
            .await
        }
        .await;
        if let Err(error) = result {
            tracing::error!(%error, hand = %s.row, "casino: a blackjack hand could not be settled");
        }
    }
}

/// The driver of a table: moves the round along until the table closes.
async fn drive(ctl: Arc<TableCtl>, db: PgPool) {
    loop {
        tokio::time::sleep(TICK).await;
        let now = Instant::now();
        let mut st = ctl.state.lock().await;
        let mut settled = Vec::new();

        // Close a table nobody sits at.
        if st.people() == 0 {
            let since = *st.empty_since.get_or_insert(now);
            if now.duration_since(since) > EMPTY_FOR && st.phase != Phase::Playing {
                st.closed = true;
                let id = st.id;
                st.changed(&ctl.version);
                drop(st);
                SALLE.close(id);
                return;
            }
        } else {
            st.empty_since = None;
        }

        match st.phase {
            Phase::Betting => {
                // The bots' bets, each at its moment.
                let bet = st.bot_bet();
                let mut moved = false;
                for seat in st.seats.iter_mut().flatten() {
                    if let Sitter::Bot {
                        bet_at: Some(at), ..
                    } = seat.sitter
                        && now >= at
                        && seat.play.is_none()
                    {
                        seat.play = Some(Play {
                            bet,
                            ..Play::default()
                        });
                        moved = true;
                    }
                }
                if moved {
                    st.changed(&ctl.version);
                }
                let people_bet = st
                    .seats
                    .iter()
                    .flatten()
                    .filter(|s| matches!(s.sitter, Sitter::Person { .. }) && s.play.is_some())
                    .count();
                // Everyone has bet (people, and the bots about to): deal now.
                let all_people_bet =
                    people_bet > 0 && people_bet == st.people() && !st.bots_pending(now);
                if now >= st.until || all_people_bet {
                    // Someone watching the table (its page open), and bets
                    // on it, even only the bots': deal. Bots that have not
                    // bet yet sit this round out.
                    let bets = st.seats.iter().flatten().any(|s| s.play.is_some());
                    if bets && st.watched(now) {
                        st.deal(now);
                    } else {
                        // Nobody watching: bots do not play for nobody.
                        st.start_betting(now);
                    }
                    st.changed(&ctl.version);
                }
            }
            Phase::Playing => {
                match st.turn {
                    Some(i) => {
                        let bot_move = match &st.seats[i] {
                            Some(Seat {
                                sitter:
                                    Sitter::Bot {
                                        act_at: Some(at), ..
                                    },
                                play: Some(play),
                            }) if now >= *at => Some(basic_strategy(
                                &play.cards,
                                st.dealer.first().copied().unwrap_or(0),
                            )),
                            _ => None,
                        };
                        if let Some(action) = bot_move {
                            st.act(i, action, now);
                            let still = st.turn == Some(i);
                            if let Some(Seat {
                                sitter: Sitter::Bot { act_at, .. },
                                ..
                            }) = &mut st.seats[i]
                                && still
                            {
                                *act_at = Some(now + random_ms(600, 1400));
                            }
                            st.changed(&ctl.version);
                        } else if now >= st.until {
                            // Out of time: stand.
                            st.act(i, Action::Stand, now);
                            st.changed(&ctl.version);
                        }
                    }
                    None => {
                        settled = st.settle();
                        st.until = now + RESULTS;
                        st.changed(&ctl.version);
                    }
                }
            }
            Phase::Results => {
                if now >= st.until {
                    st.start_betting(now);
                    st.changed(&ctl.version);
                }
            }
        }
        drop(st);
        if !settled.is_empty() {
            write_settled(&db, settled).await;
            // The balances changed: readers fetch them again.
            let mut st = ctl.state.lock().await;
            st.changed(&ctl.version);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(r: u8) -> Card {
        r - 1
    }

    #[test]
    fn basic_strategy_plays_by_the_book() {
        assert_eq!(basic_strategy(&[c(10), c(6)], c(10)), Action::Hit);
        assert_eq!(basic_strategy(&[c(10), c(6)], c(5)), Action::Stand);
        assert_eq!(basic_strategy(&[c(10), c(2)], c(4)), Action::Stand);
        assert_eq!(basic_strategy(&[c(10), c(2)], c(2)), Action::Hit);
        assert_eq!(basic_strategy(&[c(6), c(5)], c(10)), Action::Double);
        assert_eq!(basic_strategy(&[c(1), c(6)], c(7)), Action::Hit);
        assert_eq!(basic_strategy(&[c(1), c(8)], c(10)), Action::Stand);
        assert_eq!(basic_strategy(&[c(10), c(9)], c(1)), Action::Stand);
    }

    fn table() -> TableState {
        TableState {
            id: Uuid::nil(),
            level: &blackjack::TABLES[1],
            seats: Default::default(),
            phase: Phase::Betting,
            until: Instant::now(),
            turn: None,
            dealer: Vec::new(),
            shoe: Vec::new(),
            version: 0,
            empty_since: None,
            closed: false,
        }
    }

    #[test]
    fn bots_fill_up_to_three_and_give_way_to_people() {
        let mut t = table();
        t.seat_person(1, "ada", None);
        t.fill_with_bots();
        assert_eq!(t.people(), 1);
        assert_eq!(t.seats.iter().flatten().count(), 3);
        t.seat_person(2, "emmy", None);
        t.seat_person(3, "alan", None);
        t.fill_with_bots();
        assert_eq!(t.people(), 3);
        assert_eq!(t.seats.iter().flatten().count(), 3);
        for u in 4..=5 {
            t.seat_person(u, "x", None);
        }
        assert_eq!(t.people(), 5);
    }

    /// A table in play: one person with `cards` and a bet of 10, the dealer
    /// with `dealer`, and a shoe that deals `next` in this order.
    fn playing(cards: &[Card], dealer: &[Card], next: &[Card]) -> TableState {
        let mut t = table();
        t.seat_person(1, "ada", None);
        if let Some(s) = t.seats[0].as_mut() {
            s.play = Some(Play {
                bet: 10,
                row: Some(Uuid::nil()),
                cards: cards.to_vec(),
                ..Play::default()
            });
        }
        t.dealer = dealer.to_vec();
        // Under 20 cards the shoe is shuffled again: pad it.
        t.shoe = std::iter::repeat_n(c(2), 40)
            .chain(next.iter().rev().copied())
            .collect();
        t.phase = Phase::Playing;
        t.turn = Some(0);
        t
    }

    fn play_of(t: &TableState) -> Play {
        t.seats[0]
            .as_ref()
            .and_then(|s| s.play.clone())
            .unwrap_or_default()
    }

    #[test]
    fn a_pair_splits_into_two_hands_played_in_turn() {
        let now = Instant::now();
        // 8, 8 against a 10, 7: the hands get a 3 and a 10.
        let mut t = playing(
            &[c(8), c(8) + 13],
            &[c(10), c(7)],
            &[c(3), c(10), c(9), c(5)],
        );
        assert!(t.open_action(0, Action::Split));
        assert!(t.act(0, Action::Split, now));
        let p = play_of(&t);
        assert_eq!(p.cards, vec![c(8), c(3)]);
        assert_eq!(
            p.split.as_ref().map(|s| s.cards.clone()),
            Some(vec![c(8) + 13, c(10)])
        );
        assert_eq!((p.active(), p.staked()), (0, 20));
        // Once only; the first hand is still to play.
        assert!(!t.open_action(0, Action::Split));
        assert_eq!(t.turn, Some(0));

        // The first hand doubles on 11 and gets a 9: 20. The second stands on 18.
        assert!(t.act(0, Action::Double, now));
        assert_eq!((play_of(&t).active(), t.turn), (1, Some(0)));
        assert!(t.open_action(0, Action::Double));
        assert!(t.act(0, Action::Stand, now));
        assert_eq!(t.turn, None);

        let settled = t.settle();
        let p = play_of(&t);
        assert_eq!((p.outcome, p.payout), (Some(Outcome::Win), Some(40)));
        let s = p.split.clone().unwrap_or_default();
        assert_eq!((s.outcome, s.payout), (Some(Outcome::Win), Some(20)));
        // 30 staked (10, doubled, and 10), 60 back.
        assert_eq!(p.staked(), 30);
        assert_eq!(settled.len(), 1);
        assert_eq!((settled[0].payout, settled[0].outcome), (60, Outcome::Win));
        assert_eq!(settled[0].state["staked"], 30);
        assert_eq!(settled[0].state["split"]["outcome"], "win");
    }

    #[test]
    fn split_aces_get_one_card_each_and_a_21_is_not_a_natural() {
        let now = Instant::now();
        let mut t = playing(&[c(1), c(1) + 13], &[c(10), c(9)], &[c(13), c(5)]);
        assert!(t.act(0, Action::Split, now));
        // Both hands are over: the turn goes to the dealer.
        assert_eq!(t.turn, None);
        t.settle();
        let p = play_of(&t);
        // A, K after a split pays 1 to 1; A, 5 loses to 19.
        assert_eq!((p.outcome, p.payout), (Some(Outcome::Win), Some(20)));
        let s = p.split.unwrap_or_default();
        assert_eq!((s.outcome, s.payout), (Some(Outcome::Lose), Some(0)));
    }

    #[test]
    fn only_two_cards_of_the_same_value_split() {
        let now = Instant::now();
        // A ten and a king do.
        assert!(playing(&[c(10), c(13)], &[c(5), c(6)], &[]).open_action(0, Action::Split));
        // 9 and 10 do not; neither do three cards.
        let mut t = playing(&[c(9), c(10)], &[c(5), c(6)], &[]);
        assert!(!t.open_action(0, Action::Split));
        assert!(!t.act(0, Action::Split, now));
        let mut t = playing(&[c(4), c(4)], &[c(5), c(6)], &[c(2)]);
        assert!(t.act(0, Action::Hit, now));
        assert!(!t.open_action(0, Action::Split));
        // Bots never split a pair.
        assert_ne!(basic_strategy(&[c(8), c(8)], c(10)), Action::Split);
    }

    #[test]
    fn a_split_hand_that_busts_passes_to_the_second_with_its_own_time() {
        let now = Instant::now();
        let mut t = playing(
            &[c(9), c(9) + 13],
            &[c(10), c(7)],
            &[c(6), c(2), c(10), c(10)],
        );
        assert!(t.act(0, Action::Split, now));
        t.until = now;
        // 9, 6 draws a 10: bust, on to the second hand (9, 2).
        assert!(t.act(0, Action::Hit, now));
        assert_eq!((play_of(&t).active(), t.turn), (1, Some(0)));
        assert_eq!(t.until, now + TURN);
        // Out of time stands the second hand, and the seat is done.
        assert!(t.act(0, Action::Stand, now));
        assert_eq!(t.turn, None);
        let settled = t.settle();
        let p = play_of(&t);
        assert_eq!(p.outcome, Some(Outcome::Bust));
        // 11 loses to 17: nothing back, the row says lose.
        assert_eq!((settled[0].payout, settled[0].outcome), (0, Outcome::Lose));
    }

    #[test]
    fn a_round_settles_against_the_dealer() {
        let mut t = table();
        t.seat_person(1, "ada", None);
        if let Some(s) = t.seats[0].as_mut() {
            s.play = Some(Play {
                bet: 10,
                ..Play::default()
            });
        }
        let now = Instant::now();
        t.deal(now);
        assert_eq!(t.dealer.len(), 2);
        while let Some(i) = t.turn {
            assert!(t.act(i, Action::Stand, now));
        }
        let settled = t.settle();
        assert_eq!(t.phase, Phase::Results);
        let play = t.seats[0]
            .as_ref()
            .and_then(|s| s.play.as_ref())
            .cloned()
            .unwrap_or_default();
        assert!(play.outcome.is_some());
        assert!(
            settled.is_empty(),
            "no row: nothing to write for a hand without one"
        );
    }
}
