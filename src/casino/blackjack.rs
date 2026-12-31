//! Blackjack against the dealer, one hand at a time.
//!
//! Several tables (`TABLES`), each with its bet limits and its number of
//! decks, shuffled for each hand. The player may hit, stand, or double
//! on the first two cards (the stake doubles, one card more, then the
//! dealer plays). At the tables (`salle`), two first cards of the same
//! value may be split into two hands. No insurance. The dealer draws to 16 and stands
//! on every 17, soft ones included. A natural blackjack pays 3 to 2
//! (rounded down), a win 1 to 1, a tie gives the stake back.

use serde::{Deserialize, Serialize};

use super::random_below;

/// A blackjack table: its bet limits and the decks in its shoe. The rules
/// are the same at every table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Table {
    pub slug: &'static str,
    pub min_bet: i64,
    /// `None`: no limit but the balance.
    pub max_bet: Option<i64>,
    pub decks: usize,
}

/// The tables, from the smallest stakes to the largest.
pub const TABLES: [Table; 3] = [
    Table {
        slug: "decouverte",
        min_bet: 1,
        max_bet: Some(25),
        decks: 2,
    },
    Table {
        slug: "classique",
        min_bet: 10,
        max_bet: Some(500),
        decks: 6,
    },
    Table {
        slug: "salon-prive",
        min_bet: 100,
        max_bet: None,
        decks: 8,
    },
];

/// The table named `slug`.
pub fn table(slug: &str) -> Option<&'static Table> {
    TABLES.iter().find(|t| t.slug == slug)
}

/// A card, 0 to 51: rank `n % 13` (0 = ace … 12 = king), suit `n / 13`
/// (0 spades, 1 hearts, 2 diamonds, 3 clubs).
pub type Card = u8;

/// What the player may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Hit,
    Stand,
    Double,
    /// Two first cards of the same value become two hands, each with the
    /// bet (`salle` only: `Hand` has one hand).
    Split,
}

/// How a hand ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A natural blackjack against a dealer without one: 3 to 2.
    Blackjack,
    Win,
    Push,
    Lose,
    /// The player went over 21.
    Bust,
}

/// A hand in play or ended, as stored (`game.casino_blackjack.state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hand {
    /// The cards left in the shoe, drawn from the end.
    pub shoe: Vec<Card>,
    pub player: Vec<Card>,
    pub dealer: Vec<Card>,
    pub doubled: bool,
    /// Set once the hand is over.
    pub outcome: Option<Outcome>,
}

/// The rank's code: `A`, `2`…`10`, `J`, `Q`, `K`.
pub fn rank(card: Card) -> &'static str {
    [
        "A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K",
    ][usize::from(card % 13)]
}

/// The suit's code: `S`, `H`, `D`, `C`.
pub fn suit(card: Card) -> &'static str {
    ["S", "H", "D", "C"][usize::from((card / 13) % 4)]
}

/// The best total of `cards`, and whether it is soft (an ace counted 11).
pub fn total(cards: &[Card]) -> (u32, bool) {
    let mut sum = 0;
    let mut aces = 0;
    for card in cards {
        let r = u32::from(card % 13) + 1;
        sum += r.min(10);
        if r == 1 {
            aces += 1;
        }
    }
    if aces > 0 && sum + 10 <= 21 {
        (sum + 10, true)
    } else {
        (sum, false)
    }
}

/// Whether two cards may be split: the same value (a ten and a king do).
pub fn same_value(a: Card, b: Card) -> bool {
    (a % 13).min(9) == (b % 13).min(9)
}

/// Two cards making 21.
pub fn is_blackjack(cards: &[Card]) -> bool {
    cards.len() == 2 && total(cards).0 == 21
}

/// A fresh shoe of `decks` decks, shuffled (Fisher–Yates). `None` if the
/// random generator fails.
pub fn shoe(decks: usize) -> Option<Vec<Card>> {
    let mut cards: Vec<Card> = (0..decks).flat_map(|_| 0..52u8).collect();
    for i in (1..cards.len()).rev() {
        let j = random_below(u32::try_from(i + 1).ok()?)? as usize;
        cards.swap(i, j);
    }
    Some(cards)
}

impl Hand {
    /// Deals two cards each from `shoe`. Settled at once when either side
    /// has a blackjack.
    pub fn deal(mut shoe: Vec<Card>) -> Option<Self> {
        let mut draw = || shoe_pop(&mut shoe);
        let (p1, d1, p2, d2) = (draw()?, draw()?, draw()?, draw()?);
        let mut hand = Self {
            shoe,
            player: vec![p1, p2],
            dealer: vec![d1, d2],
            doubled: false,
            outcome: None,
        };
        let (player, dealer) = (is_blackjack(&hand.player), is_blackjack(&hand.dealer));
        hand.outcome = match (player, dealer) {
            (true, true) => Some(Outcome::Push),
            (true, false) => Some(Outcome::Blackjack),
            (false, true) => Some(Outcome::Lose),
            (false, false) => None,
        };
        Some(hand)
    }

    /// The actions open to the player now.
    pub fn actions(&self) -> Vec<Action> {
        if self.outcome.is_some() {
            return Vec::new();
        }
        let mut actions = vec![Action::Hit, Action::Stand];
        if self.player.len() == 2 && !self.doubled {
            actions.push(Action::Double);
        }
        actions
    }

    /// Plays `action`. `false` if it is not open now (or the shoe ran out,
    /// which six decks never do in one hand).
    pub fn play(&mut self, action: Action) -> bool {
        if !self.actions().contains(&action) {
            return false;
        }
        match action {
            Action::Hit => {
                let Some(card) = shoe_pop(&mut self.shoe) else {
                    return false;
                };
                self.player.push(card);
                let (sum, _) = total(&self.player);
                if sum > 21 {
                    self.outcome = Some(Outcome::Bust);
                } else if sum == 21 {
                    return self.dealer_plays();
                }
                true
            }
            Action::Stand => self.dealer_plays(),
            Action::Double => {
                let Some(card) = shoe_pop(&mut self.shoe) else {
                    return false;
                };
                self.doubled = true;
                self.player.push(card);
                if total(&self.player).0 > 21 {
                    self.outcome = Some(Outcome::Bust);
                    true
                } else {
                    self.dealer_plays()
                }
            }
            Action::Split => false,
        }
    }

    /// The dealer draws to 16, stands on 17, then the hand is settled.
    fn dealer_plays(&mut self) -> bool {
        while total(&self.dealer).0 < 17 {
            let Some(card) = shoe_pop(&mut self.shoe) else {
                return false;
            };
            self.dealer.push(card);
        }
        let (player, dealer) = (total(&self.player).0, total(&self.dealer).0);
        self.outcome = Some(if dealer > 21 || player > dealer {
            Outcome::Win
        } else if player == dealer {
            Outcome::Push
        } else {
            Outcome::Lose
        });
        true
    }

    /// The stake on the table: the bet, twice it once doubled.
    pub fn stake(&self, bet: i64) -> i64 {
        if self.doubled {
            bet.saturating_mul(2)
        } else {
            bet
        }
    }

    /// What the player gets back once the hand is over (stake included).
    pub fn payout(&self, bet: i64) -> i64 {
        let stake = self.stake(bet);
        match self.outcome {
            Some(Outcome::Blackjack) => stake.saturating_add(stake.saturating_mul(3) / 2),
            Some(Outcome::Win) => stake.saturating_mul(2),
            Some(Outcome::Push) => stake,
            _ => 0,
        }
    }
}

fn shoe_pop(shoe: &mut Vec<Card>) -> Option<Card> {
    shoe.pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card of rank `r` (1 = ace … 13 = king), in spades.
    fn c(r: u8) -> Card {
        r - 1
    }

    /// A shoe that deals `cards` in this order.
    fn stacked(cards: &[Card]) -> Vec<Card> {
        cards.iter().rev().copied().collect()
    }

    #[test]
    fn totals_count_aces_as_1_or_11() {
        assert_eq!(total(&[c(1), c(6)]), (17, true));
        assert_eq!(total(&[c(1), c(6), c(10)]), (17, false));
        assert_eq!(total(&[c(1), c(1), c(9)]), (21, true));
        assert_eq!(total(&[c(13), c(12)]), (20, false));
        assert!(is_blackjack(&[c(1), c(11)]));
        assert!(!is_blackjack(&[c(7), c(7), c(7)]));
        assert!(same_value(c(8), c(8) + 13));
        assert!(same_value(c(10), c(13)));
        assert!(!same_value(c(1), c(11)));
        assert!(!same_value(c(9), c(10)));
    }

    #[test]
    fn a_shoe_holds_six_full_decks() {
        let mut shoe = shoe(6).unwrap_or_default();
        assert_eq!(shoe.len(), 312);
        shoe.sort_unstable();
        let mut expected: Vec<Card> = (0..6).flat_map(|_| 0..52u8).collect();
        expected.sort_unstable();
        assert_eq!(shoe, expected);
    }

    #[test]
    fn a_natural_pays_3_to_2_at_once() {
        // Player A, K; dealer 9, 7.
        let hand =
            Hand::deal(stacked(&[c(1), c(9), c(13), c(7)])).unwrap_or_else(|| unreachable!());
        assert_eq!(hand.outcome, Some(Outcome::Blackjack));
        assert!(hand.actions().is_empty());
        assert_eq!(hand.payout(10), 25);
        assert_eq!(hand.payout(3), 7);
    }

    #[test]
    fn two_naturals_push() {
        let hand =
            Hand::deal(stacked(&[c(1), c(1), c(13), c(12)])).unwrap_or_else(|| unreachable!());
        assert_eq!(hand.outcome, Some(Outcome::Push));
        assert_eq!(hand.payout(10), 10);
    }

    #[test]
    fn going_over_21_busts() {
        // Player 10, 6; dealer 9, 8; then the player draws a king.
        let mut hand = Hand::deal(stacked(&[c(10), c(9), c(6), c(8), c(13)]))
            .unwrap_or_else(|| unreachable!());
        assert!(hand.play(Action::Hit));
        assert_eq!(hand.outcome, Some(Outcome::Bust));
        assert_eq!(hand.payout(10), 0);
        assert!(!hand.play(Action::Stand));
    }

    #[test]
    fn the_dealer_draws_to_16_and_stands_on_soft_17() {
        // Player 10, 9 stands; dealer 6, 10 draws: a 5 makes 21.
        let mut hand = Hand::deal(stacked(&[c(10), c(6), c(9), c(10), c(5)]))
            .unwrap_or_else(|| unreachable!());
        assert!(hand.play(Action::Stand));
        assert_eq!(total(&hand.dealer).0, 21);
        assert_eq!(hand.outcome, Some(Outcome::Lose));

        // Dealer A, 6 (soft 17) stands; the player's 19 wins.
        let mut hand =
            Hand::deal(stacked(&[c(10), c(1), c(9), c(6)])).unwrap_or_else(|| unreachable!());
        assert!(hand.play(Action::Stand));
        assert_eq!(hand.dealer.len(), 2);
        assert_eq!(hand.outcome, Some(Outcome::Win));
        assert_eq!(hand.payout(10), 20);
    }

    #[test]
    fn doubling_takes_one_card_and_doubles_the_stake() {
        // Player 5, 6 doubles and gets a 10 (21); dealer 10, 7 stands.
        let mut hand = Hand::deal(stacked(&[c(5), c(10), c(6), c(7), c(10)]))
            .unwrap_or_else(|| unreachable!());
        assert!(hand.actions().contains(&Action::Double));
        assert!(hand.play(Action::Double));
        assert_eq!(hand.player.len(), 3);
        assert_eq!(hand.outcome, Some(Outcome::Win));
        assert_eq!(hand.stake(10), 20);
        assert_eq!(hand.payout(10), 40);
    }

    #[test]
    fn doubling_is_only_open_on_two_cards() {
        let mut hand =
            Hand::deal(stacked(&[c(2), c(10), c(3), c(7), c(2)])).unwrap_or_else(|| unreachable!());
        assert!(hand.play(Action::Hit));
        assert!(!hand.actions().contains(&Action::Double));
        assert!(!hand.play(Action::Double));
    }

    #[test]
    fn a_tie_gives_the_stake_back() {
        let mut hand =
            Hand::deal(stacked(&[c(10), c(10), c(8), c(8)])).unwrap_or_else(|| unreachable!());
        assert!(hand.play(Action::Stand));
        assert_eq!(hand.outcome, Some(Outcome::Push));
        assert_eq!(hand.payout(7), 7);
    }

    #[test]
    fn tables_go_up_in_stakes() {
        assert_eq!(table("classique").map(|t| t.decks), Some(6));
        assert!(table("casino-royal").is_none());
        assert!(TABLES.windows(2).all(|w| w[0].min_bet < w[1].min_bet));
        assert_eq!(shoe(2).map(|s| s.len()), Some(104));
    }

    #[test]
    fn cards_have_codes() {
        assert_eq!((rank(0), suit(0)), ("A", "S"));
        assert_eq!((rank(22), suit(22)), ("10", "H"));
        assert_eq!((rank(51), suit(51)), ("K", "C"));
    }
}
