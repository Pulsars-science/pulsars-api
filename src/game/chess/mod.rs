//! Online chess (`docs/chess-protocol.md`), on the game server of the
//! duels: same socket, sessions, hub, matchmaking, ratings and tables.
//!
//! - [`board`]: the rules: positions, legal moves, FEN, UCI and SAN;
//! - [`game`]: the pure state machine of a game: turns, clocks, draw
//!   offers, disconnections, endings;
//! - [`runner`]: the task of a game, around [`game::ChessGame`];
//! - [`store`]: its rows, written with the ratings in one transaction.

pub mod board;
pub mod game;
pub mod runner;
pub mod store;

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Its key in `game.matches.subject` and `game.ratings.subject`: one rating
/// for every clock.
pub const SUBJECT: &str = "chess";

/// `{"initial": seconds, "increment": seconds}`, one of [`TimeControl::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "TimeControlWire")]
pub struct TimeControl {
    pub initial: u32,
    pub increment: u32,
}

#[derive(Deserialize)]
struct TimeControlWire {
    initial: u32,
    increment: u32,
}

impl TimeControl {
    /// `(initial, increment)`, in seconds.
    pub const ALL: [(u32, u32); 9] = [
        (60, 0),
        (180, 0),
        (180, 2),
        (300, 0),
        (300, 3),
        (600, 0),
        (600, 5),
        (900, 10),
        (1800, 0),
    ];

    /// As stored in `game.matches.rules`.
    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({"initial": self.initial, "increment": self.increment})
    }
}

impl TryFrom<TimeControlWire> for TimeControl {
    type Error = String;

    fn try_from(wire: TimeControlWire) -> Result<Self, String> {
        if Self::ALL.contains(&(wire.initial, wire.increment)) {
            return Ok(Self {
                initial: wire.initial,
                increment: wire.increment,
            });
        }
        let allowed: Vec<String> = Self::ALL.iter().map(|(i, p)| format!("{i}+{p}")).collect();
        Err(format!("clock must be one of: {}", allowed.join(", ")))
    }
}

/// Timings of the chess games. The default is the protocol; tests shorten
/// them.
#[derive(Debug, Clone, Copy)]
pub struct ChessSettings {
    /// For White's first move, then for Black's first reply.
    pub first_move: Duration,
    /// Reconnection grace after a disconnection.
    pub grace: Duration,
    /// A private room nobody joined closes after this.
    pub room_ttl: Duration,
    /// Time on each clock instead of the chosen `initial`, for the tests
    /// (the shortest clock is a minute).
    pub initial: Option<Duration>,
}

impl Default for ChessSettings {
    fn default() -> Self {
        Self {
            first_move: Duration::from_secs(30),
            grace: Duration::from_secs(60),
            room_ttl: Duration::from_secs(30 * 60),
            initial: None,
        }
    }
}

pub(crate) fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX / 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_listed_clocks() {
        for (initial, increment) in TimeControl::ALL {
            let raw = json!({"initial": initial, "increment": increment});
            let clock: TimeControl = serde_json::from_value(raw.clone()).expect("allowed");
            assert_eq!(clock.to_json(), raw);
            assert_eq!(serde_json::to_value(clock).unwrap_or_default(), raw);
        }
        for bad in [
            json!({"initial": 60, "increment": 1}),
            json!({"initial": 0, "increment": 0}),
            json!({"initial": 60}),
            json!("60+0"),
        ] {
            assert!(serde_json::from_value::<TimeControl>(bad).is_err());
        }
    }
}
