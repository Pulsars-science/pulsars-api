//! European roulette: one zero, numbers 0 to 36. A spin settles every bet
//! placed with it. A winning bet gets its stake back plus `stake × odds`;
//! a losing one loses its stake. The zero loses every bet but the one on 0.

use serde::{Deserialize, Serialize};

/// The red numbers of a European wheel; the others from 1 to 36 are black.
pub const RED: [u8; 18] = [
    1, 3, 5, 7, 9, 12, 14, 16, 18, 19, 21, 23, 25, 27, 30, 32, 34, 36,
];

/// The most bets one spin may carry.
pub const MAX_BETS: usize = 40;

/// What a bet is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One number, 0 to 36 (`value`). Pays 35 to 1.
    Number,
    Red,
    Black,
    Even,
    Odd,
    /// 1 to 18.
    Low,
    /// 19 to 36.
    High,
    /// 1–12, 13–24 or 25–36 (`value` 1, 2 or 3). Pays 2 to 1.
    Dozen,
    /// The column of 1, 2 or 3 (`value`): n with n mod 3 = 1, 2, 0. Pays 2 to 1.
    Column,
}

/// A bet as the client sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bet {
    pub kind: Kind,
    /// The number (0–36), the dozen or the column (1–3); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u8>,
    /// The stake, in brains, at least 1.
    pub amount: i64,
}

/// The colour of a number: `green` for 0.
pub fn color(number: u8) -> &'static str {
    if number == 0 {
        "green"
    } else if RED.contains(&number) {
        "red"
    } else {
        "black"
    }
}

/// Why a bet is refused, as a stable code and a sentence.
pub fn check(bet: &Bet) -> Result<(), (&'static str, &'static str)> {
    if bet.amount < 1 {
        return Err(("too_small", "A stake is at least 1 brain."));
    }
    match (bet.kind, bet.value) {
        (Kind::Number, Some(0..=36)) => Ok(()),
        (Kind::Number, _) => Err(("invalid_value", "A number bet needs a value from 0 to 36.")),
        (Kind::Dozen | Kind::Column, Some(1..=3)) => Ok(()),
        (Kind::Dozen | Kind::Column, _) => Err((
            "invalid_value",
            "A dozen or column bet needs a value from 1 to 3.",
        )),
        (_, None) => Ok(()),
        (_, Some(_)) => Err(("invalid_value", "This bet takes no value.")),
    }
}

/// What a winning bet pays on top of its stake, per brain staked.
pub fn odds(kind: Kind) -> i64 {
    match kind {
        Kind::Number => 35,
        Kind::Dozen | Kind::Column => 2,
        _ => 1,
    }
}

/// Whether `bet` wins when the ball lands on `number`.
pub fn wins(bet: &Bet, number: u8) -> bool {
    let value = bet.value.unwrap_or(0);
    if number == 0 {
        return bet.kind == Kind::Number && value == 0;
    }
    match bet.kind {
        Kind::Number => value == number,
        Kind::Red => RED.contains(&number),
        Kind::Black => !RED.contains(&number),
        Kind::Even => number.is_multiple_of(2),
        Kind::Odd => number % 2 == 1,
        Kind::Low => number <= 18,
        Kind::High => number >= 19,
        Kind::Dozen => (number - 1) / 12 + 1 == value,
        Kind::Column => {
            let column = match number % 3 {
                1 => 1,
                2 => 2,
                _ => 3,
            };
            column == value
        }
    }
}

/// What `bet` gives back when the ball lands on `number`: the stake plus
/// the winnings, or 0.
pub fn payout(bet: &Bet, number: u8) -> i64 {
    if wins(bet, number) {
        bet.amount.saturating_mul(odds(bet.kind) + 1)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bet(kind: Kind, value: Option<u8>) -> Bet {
        Bet {
            kind,
            value,
            amount: 10,
        }
    }

    #[test]
    fn colours_follow_the_wheel() {
        assert_eq!(color(0), "green");
        assert_eq!(color(1), "red");
        assert_eq!(color(2), "black");
        assert_eq!(color(36), "red");
        assert_eq!((1..=36).filter(|n| color(*n) == "red").count(), 18);
    }

    #[test]
    fn a_number_pays_35_to_1() {
        assert_eq!(payout(&bet(Kind::Number, Some(17)), 17), 360);
        assert_eq!(payout(&bet(Kind::Number, Some(17)), 18), 0);
        assert_eq!(payout(&bet(Kind::Number, Some(0)), 0), 360);
    }

    #[test]
    fn even_chances_pay_1_to_1_and_lose_on_zero() {
        assert_eq!(payout(&bet(Kind::Red, None), 1), 20);
        assert_eq!(payout(&bet(Kind::Black, None), 1), 0);
        assert_eq!(payout(&bet(Kind::Even, None), 2), 20);
        assert_eq!(payout(&bet(Kind::Odd, None), 2), 0);
        assert_eq!(payout(&bet(Kind::Low, None), 18), 20);
        assert_eq!(payout(&bet(Kind::High, None), 19), 20);
        for kind in [
            Kind::Red,
            Kind::Black,
            Kind::Even,
            Kind::Odd,
            Kind::Low,
            Kind::High,
        ] {
            assert_eq!(payout(&bet(kind, None), 0), 0);
        }
    }

    #[test]
    fn dozens_and_columns_pay_2_to_1() {
        assert_eq!(payout(&bet(Kind::Dozen, Some(1)), 12), 30);
        assert_eq!(payout(&bet(Kind::Dozen, Some(2)), 13), 30);
        assert_eq!(payout(&bet(Kind::Dozen, Some(3)), 36), 30);
        assert_eq!(payout(&bet(Kind::Dozen, Some(1)), 13), 0);
        assert_eq!(payout(&bet(Kind::Column, Some(1)), 34), 30);
        assert_eq!(payout(&bet(Kind::Column, Some(2)), 35), 30);
        assert_eq!(payout(&bet(Kind::Column, Some(3)), 36), 30);
        assert_eq!(payout(&bet(Kind::Column, Some(3)), 0), 0);
    }

    #[test]
    fn bad_bets_are_refused() {
        assert!(check(&bet(Kind::Number, None)).is_err());
        assert!(check(&bet(Kind::Number, Some(37))).is_err());
        assert!(check(&bet(Kind::Dozen, Some(0))).is_err());
        assert!(check(&bet(Kind::Red, Some(1))).is_err());
        assert!(
            check(&Bet {
                kind: Kind::Red,
                value: None,
                amount: 0
            })
            .is_err()
        );
        assert!(check(&bet(Kind::Column, Some(2))).is_ok());
    }

    #[test]
    fn the_house_edge_is_one_in_37() {
        // Over the 37 pockets, a 1-brain bet on red gives back 36 brains
        // for 37 staked, like a straight-up bet.
        let red = Bet {
            kind: Kind::Red,
            value: None,
            amount: 1,
        };
        let straight = Bet {
            kind: Kind::Number,
            value: Some(7),
            amount: 1,
        };
        let back = |b: &Bet| (0..=36).map(|n| payout(b, n)).sum::<i64>();
        assert_eq!(back(&red), 36);
        assert_eq!(back(&straight), 36);
    }
}
