//! The shared roulette table (`docs/contract/casino.md` §1): one table for
//! everyone, in memory. Each player lays bets on it and sees those of the
//! others; one number is drawn for all of them.
//!
//! A round: bets (the clock starts with the first bet, 20 s, shorter once
//! every bettor at the table is ready), the wheel (6 s: the number is
//! drawn and the stakes settled as it starts, the front ends spin to it),
//! the results (5 s), then a new round.
//!
//! Nothing is debited while the bets lie on the table: the stakes and the
//! winnings of a player are written together, in one transaction, when
//! the number is drawn. A process that stops loses no brains, and a player
//! whose balance no longer covers their bets by then plays nothing
//! (`void`).

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::random_below;
use super::roulette::{self, Bet};
use crate::db::brains;

/// The bets, from the first one laid.
pub const BETTING: Duration = Duration::from_secs(20);
/// The wheel: the front ends' animation, and a little more.
pub const SPINNING: Duration = Duration::from_secs(6);
pub const RESULTS: Duration = Duration::from_secs(5);
/// A player who read the table within this is at it (a reader comes back
/// at least every 8 s).
pub const WATCHING: Duration = Duration::from_secs(15);
/// A player who has not read the table for this long leaves it at the
/// next round.
pub const AWAY: Duration = Duration::from_secs(45);
/// The table stops ticking once nobody has been at it for this long.
const IDLE: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(200);
/// The last numbers shown.
pub const HISTORY: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Betting,
    Spinning,
    Results,
}

#[derive(Debug, Clone)]
pub struct Player {
    pub user_id: i64,
    pub name: String,
    pub avatar_url: Option<String>,
    /// When they last read the table.
    pub seen: Instant,
    pub bets: Vec<Bet>,
    pub ready: bool,
    /// Once the number is drawn: what their bets gave back (stakes
    /// included).
    pub won: Option<i64>,
    /// Their bets were not played: the balance no longer covered them.
    pub void: bool,
}

impl Player {
    pub fn staked(&self) -> i64 {
        self.bets
            .iter()
            .fold(0i64, |sum, b| sum.saturating_add(b.amount))
    }
}

#[derive(Debug)]
pub struct TableState {
    pub round: Uuid,
    pub phase: Phase,
    /// When the phase ends; `None` while no bet lies on the table.
    pub until: Option<Instant>,
    /// The number drawn, from the wheel on.
    pub number: Option<u8>,
    /// In order of arrival.
    pub players: Vec<Player>,
    /// The last numbers, newest first.
    pub history: VecDeque<u8>,
    pub version: u64,
}

impl Default for TableState {
    fn default() -> Self {
        Self {
            round: Uuid::now_v7(),
            phase: Phase::Betting,
            until: None,
            number: None,
            players: Vec::new(),
            history: VecDeque::new(),
            version: 0,
        }
    }
}

impl TableState {
    pub fn changed(&mut self, tx: &watch::Sender<u64>) {
        self.version += 1;
        tx.send_replace(self.version);
    }

    pub fn player(&self, user_id: i64) -> Option<&Player> {
        self.players.iter().find(|p| p.user_id == user_id)
    }

    /// Marks the player as reading the table. `false` when they are not at
    /// it yet: `sit` them first.
    pub fn present(&mut self, user_id: i64, now: Instant) -> bool {
        match self.players.iter_mut().find(|p| p.user_id == user_id) {
            Some(player) => {
                player.seen = now;
                true
            }
            None => false,
        }
    }

    pub fn sit(&mut self, user_id: i64, name: String, avatar_url: Option<String>, now: Instant) {
        if !self.present(user_id, now) {
            self.players.push(Player {
                user_id,
                name,
                avatar_url,
                seen: now,
                bets: Vec::new(),
                ready: false,
                won: None,
                void: false,
            });
        }
    }

    /// Replaces the bets of a player at the table. `false` when the bets
    /// are closed, or the player is not at the table.
    pub fn place(&mut self, user_id: i64, bets: Vec<Bet>, ready: bool, now: Instant) -> bool {
        if self.phase != Phase::Betting {
            return false;
        }
        let Some(player) = self.players.iter_mut().find(|p| p.user_id == user_id) else {
            return false;
        };
        player.seen = now;
        player.ready = ready && !bets.is_empty();
        player.bets = bets;
        // The clock starts with the first bet of the round.
        if self.until.is_none() && self.players.iter().any(|p| !p.bets.is_empty()) {
            self.until = Some(now + BETTING);
        }
        true
    }

    /// Whether the bets close now: there are some, and the time is up or
    /// every bettor at the table is ready.
    pub fn due(&mut self, now: Instant) -> bool {
        if self.phase != Phase::Betting {
            return false;
        }
        if !self.players.iter().any(|p| !p.bets.is_empty()) {
            // Everyone took their bets back: the clock waits again.
            self.until = None;
            return false;
        }
        let mut here = self
            .players
            .iter()
            .filter(|p| !p.bets.is_empty() && now.duration_since(p.seen) < WATCHING)
            .peekable();
        let all_ready = here.peek().is_some() && here.all(|p| p.ready);
        all_ready || self.until.is_some_and(|until| now >= until)
    }

    /// The wheel starts: `number` is out, `outcomes` says what each bettor
    /// got back (`None`: their bets were not played).
    pub fn spin(&mut self, number: u8, outcomes: &[(i64, Option<i64>)], now: Instant) {
        self.phase = Phase::Spinning;
        self.until = Some(now + SPINNING);
        self.number = Some(number);
        for player in &mut self.players {
            if player.bets.is_empty() {
                continue;
            }
            match outcomes.iter().find(|(id, _)| *id == player.user_id) {
                Some((_, Some(won))) => player.won = Some(*won),
                _ => player.void = true,
            }
        }
    }

    pub fn show_results(&mut self, now: Instant) {
        self.phase = Phase::Results;
        self.until = Some(now + RESULTS);
        if let Some(number) = self.number {
            self.history.push_front(number);
            self.history.truncate(HISTORY);
        }
    }

    /// A new round: the table is cleared, those who left are gone.
    pub fn next_round(&mut self, now: Instant) {
        self.round = Uuid::now_v7();
        self.phase = Phase::Betting;
        self.until = None;
        self.number = None;
        self.players.retain(|p| now.duration_since(p.seen) < AWAY);
        for player in &mut self.players {
            player.bets.clear();
            player.ready = false;
            player.won = None;
            player.void = false;
        }
    }
}

/// The table and what wakes its readers.
#[derive(Default)]
pub struct Tapis {
    pub state: Mutex<TableState>,
    pub version: watch::Sender<u64>,
    driver: std::sync::Mutex<Option<JoinHandle<()>>>,
}

pub static TAPIS: LazyLock<Arc<Tapis>> = LazyLock::new(Arc::default);

impl Tapis {
    /// Makes sure the table ticks: it stops by itself when nobody is at it
    /// (and with its runtime), and starts again with the next reader.
    pub fn start(self: &Arc<Self>, db: &PgPool) {
        let Ok(mut driver) = self.driver.lock() else {
            return;
        };
        if driver.as_ref().is_none_or(JoinHandle::is_finished) {
            *driver = Some(tokio::spawn(drive(Arc::clone(self), db.clone())));
        }
    }
}

/// The stakes and the winnings of one player, in one transaction, keys
/// `roulette:<round>:mise` and `roulette:<round>:gain`. `None` when the
/// account is gone or its balance no longer covers the stakes.
async fn settle(
    db: &PgPool,
    user_id: i64,
    round: Uuid,
    bets: &[Bet],
    number: u8,
) -> Result<Option<i64>, sqlx::Error> {
    let staked = bets
        .iter()
        .fold(0i64, |sum, b| sum.saturating_add(b.amount));
    let won: i64 = bets.iter().map(|b| roulette::payout(b, number)).sum();
    let (Ok(debit), Ok(credit)) = (i32::try_from(staked), i32::try_from(won)) else {
        return Ok(None);
    };
    let mut tx = db.begin().await?;
    let Some(balance) = brains::lock_balance(&mut tx, user_id).await? else {
        return Ok(None);
    };
    if staked > balance {
        return Ok(None);
    }
    let details = json!({"game": "roulette", "spin": round.to_string(), "number": number});
    let now = Utc::now();
    brains::credit(
        &mut tx,
        user_id,
        -debit,
        "casino",
        &format!("roulette:{round}:mise"),
        details.clone(),
        now,
    )
    .await?;
    brains::credit(
        &mut tx,
        user_id,
        credit,
        "casino",
        &format!("roulette:{round}:gain"),
        details,
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(won))
}

async fn drive(tapis: Arc<Tapis>, db: PgPool) {
    let mut idle_since: Option<Instant> = None;
    loop {
        tokio::time::sleep(TICK).await;
        let now = Instant::now();
        let mut st = tapis.state.lock().await;

        if st.players.iter().any(|p| now.duration_since(p.seen) < AWAY) {
            idle_since = None;
        } else if st.phase == Phase::Betting {
            st.players.clear();
            if now.duration_since(*idle_since.get_or_insert(now)) > IDLE {
                return;
            }
        }

        match st.phase {
            Phase::Betting => {
                if !st.due(now) {
                    continue;
                }
                let Some(number) = random_below(37).and_then(|n| u8::try_from(n).ok()) else {
                    tracing::error!("roulette: the random generator failed");
                    st.next_round(now);
                    st.changed(&tapis.version);
                    continue;
                };
                // The table stays locked while the stakes are written: no
                // bet moves between the draw and the wheel.
                let round = st.round;
                let mut outcomes = Vec::new();
                for player in st.players.iter().filter(|p| !p.bets.is_empty()) {
                    let won = match settle(&db, player.user_id, round, &player.bets, number).await {
                        Ok(won) => won,
                        Err(error) => {
                            tracing::error!(user_id = player.user_id, %error, "roulette: settling failed");
                            None
                        }
                    };
                    outcomes.push((player.user_id, won));
                }
                st.spin(number, &outcomes, Instant::now());
                st.changed(&tapis.version);
            }
            Phase::Spinning => {
                if st.until.is_none_or(|until| now >= until) {
                    st.show_results(now);
                    st.changed(&tapis.version);
                }
            }
            Phase::Results => {
                if st.until.is_none_or(|until| now >= until) {
                    st.next_round(now);
                    st.changed(&tapis.version);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::casino::roulette::Kind;

    fn red(amount: i64) -> Bet {
        Bet {
            kind: Kind::Red,
            value: None,
            amount,
        }
    }

    fn table(now: Instant) -> TableState {
        let mut t = TableState::default();
        t.sit(1, "ada".to_owned(), None, now);
        t.sit(2, "bob".to_owned(), None, now);
        t
    }

    #[test]
    fn the_clock_starts_with_the_first_bet() {
        let now = Instant::now();
        let mut t = table(now);
        assert!(!t.due(now + BETTING * 2), "no bet: the table waits");

        assert!(t.place(1, vec![red(5)], false, now));
        assert_eq!(t.until, Some(now + BETTING));
        assert!(!t.due(now + Duration::from_secs(1)));
        assert!(t.due(now + BETTING));

        // Bets taken back: the clock waits for the next first bet.
        assert!(t.place(1, Vec::new(), true, now));
        assert!(!t.due(now + BETTING));
        assert_eq!(t.until, None);
        assert!(!t.player(1).is_some_and(|p| p.ready), "ready needs bets");
    }

    #[test]
    fn the_wheel_starts_once_every_bettor_at_the_table_is_ready() {
        let now = Instant::now();
        let mut t = table(now);
        t.place(1, vec![red(5)], true, now);
        // Bob is at the table but has not bet: he holds nobody back.
        assert!(t.due(now));

        t.place(2, vec![red(3)], false, now);
        assert!(!t.due(now), "bob has bet and is not ready");
        // Bob stopped reading the table: ada no longer waits for him, and
        // his bets still play.
        let later = now + WATCHING;
        t.present(1, later);
        assert!(t.due(later));
    }

    #[test]
    fn everyone_gets_the_same_number_and_a_new_round_clears_the_table() {
        let now = Instant::now();
        let mut t = table(now);
        t.place(1, vec![red(5)], true, now);
        t.place(2, vec![red(3)], true, now);
        let round = t.round;

        t.spin(3, &[(1, Some(10)), (2, None)], now);
        assert_eq!((t.phase, t.number), (Phase::Spinning, Some(3)));
        assert_eq!(t.player(1).and_then(|p| p.won), Some(10));
        assert!(t.player(2).is_some_and(|p| p.void && p.won.is_none()));
        assert!(!t.place(1, vec![red(1)], false, now), "bets are closed");

        t.show_results(now);
        assert_eq!(t.history, VecDeque::from([3]));

        // Bob has left; ada stays, with a clear table.
        let later = now + AWAY;
        t.present(1, later);
        t.next_round(later);
        assert_ne!(t.round, round);
        assert_eq!((t.phase, t.number, t.until), (Phase::Betting, None, None));
        assert_eq!(t.players.len(), 1);
        assert!(
            t.player(1)
                .is_some_and(|p| p.bets.is_empty() && !p.ready && p.won.is_none())
        );
    }
}
