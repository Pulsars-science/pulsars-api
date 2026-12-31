//! The casino (`docs/contract/casino.md`): European roulette and blackjack,
//! played with brains. The draws happen here, on the server, with the
//! operating system's random generator; the front end only shows them.
//!
//! This module holds the rules, without the database: `routes::casino`
//! debits the stakes and credits the winnings in the brains ledger.

pub mod blackjack;
pub mod roulette;
pub mod salle;
pub mod tapis;

/// A uniform integer in `0..n`, from the operating system's generator.
/// Rejection sampling, so that no value is favoured. `None` if the
/// generator fails (or `n` is 0).
pub fn random_below(n: u32) -> Option<u32> {
    if n == 0 {
        return None;
    }
    // The largest multiple of n that fits in a u32: draws at or past it
    // are thrown away.
    let zone = u32::MAX - (u32::MAX % n);
    loop {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).ok()?;
        let value = u32::from_le_bytes(bytes);
        if value < zone {
            return Some(value % n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_values_stay_in_range() {
        for n in [1, 2, 37, 312] {
            for _ in 0..200 {
                let value = random_below(n);
                assert!(value.is_some_and(|v| v < n));
            }
        }
        assert_eq!(random_below(0), None);
    }
}
