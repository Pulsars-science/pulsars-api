# The casino

Decided with the product owner on 2026-12-04. Roulette and blackjack, played
with brains (`brains.md`), in the games front end (`/jeux/casino`). Roulette has
no bet limit; each blackjack table has its own.

## 1. Rules

The API draws everything (`src/casino/`), with the operating system's random
generator; the front end only shows the result.

**European roulette** (`POST /v1/casino/roulette`): one zero, 0 to 36. A
spin carries 1 to 40 bets, each at least 1 brain:

| `kind` | `value` | Wins when the ball lands on | Pays |
|---|---|---|---|
| `number` | 0–36 | that number | 35 to 1 |
| `red`, `black` | — | a red / black number | 1 to 1 |
| `even`, `odd` | — | an even / odd number (not 0) | 1 to 1 |
| `low`, `high` | — | 1–18 / 19–36 | 1 to 1 |
| `dozen` | 1–3 | 1–12, 13–24, 25–36 | 2 to 1 |
| `column` | 1–3 | n mod 3 = 1, 2, 0 (not 0) | 2 to 1 |

**Blackjack** (`/v1/casino/blackjack`): three tables (`TABLES` in
`src/casino/blackjack.rs`), same rules, different limits and shoes:

| `table` | Bet | Shoe |
|---|---|---|
| `decouverte` | 1 to 25 | 2 decks |
| `classique` | 10 to 500 | 6 decks |
| `salon-prive` | 100 and up, no ceiling | 8 decks |

The shoe is shuffled for each hand.
Hit, stand, or double on the first two cards (stake doubled, one card, then
the dealer plays). No split, no insurance. The dealer draws to 16 and stands
on every 17. A natural pays 3 to 2 (rounded down), a win 1 to 1, a tie gives
the stake back. A natural on either side settles the hand at once. One hand
in play per member, whatever the table (`game.casino_blackjack`,
`table_slug`); it is resumed after a reload.

## 2. Brains

Every stake is debited and every winning credited in
`site.cerveaux_mouvements`, `raison = 'casino'`, in the transaction that
draws the result, the member's row locked (`brains::lock_balance`): a stake
over the balance is refused with 409 `insufficient_brains`.

| Key | Amount |
|---|---|
| `roulette:<spin>:mise` | − total of the bets |
| `roulette:<spin>:gain` | + what the winning bets give back (stakes included); not written when 0 |
| `blackjack:<hand>:mise` | − the bet |
| `blackjack:<hand>:double` | − the bet again |
| `blackjack:<hand>:gain` | + what the hand gives back (stake included); not written when 0 |

## 3. Endpoints

Game token required (`Authorization: Bearer`), for an account: a guest gets
403. Answers are `{"data": …}`.

- `POST /v1/casino/roulette` `{"bets": [{"kind": "red", "amount": 10}, {"kind": "number", "value": 17, "amount": 5}]}`
  → `{id, number, color, bets: [{kind, value?, amount, payout}], staked, won, balance}`.
- `GET /v1/casino/blackjack` → `{tables: [{slug, min_bet, max_bet, decks}], hand: Hand | null, balance}`.
- `POST /v1/casino/blackjack` `{"table": "classique", "bet": 20}` → `{hand, balance}`; 422 on
  `table` (`unknown`) or `bet` (`below_minimum`, `above_maximum`); 409
  `hand_in_play` while one is in play.
- `POST /v1/casino/blackjack/{id}` `{"action": "hit" | "stand" | "double"}` → `{hand, balance}`.

`Hand`: `{id, table, bet, stake, doubled, player: Side, dealer: Side, status:
"playing" | "ended", outcome: "blackjack" | "win" | "push" | "lose" | "bust" |
null, payout, actions}`. `Side`: `{cards: [{rank, suit}], total, soft,
hidden}`; while the hand is in play the dealer shows one card, `hidden: 1`.
