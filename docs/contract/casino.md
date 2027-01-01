# The casino

Decided with the product owner on 2026-12-04. Roulette and blackjack, played
with brains (`brains.md`), in the games front end (`/jeux/casino`). Roulette has
no bet limit; each blackjack table has its own. Only a technical ceiling
applies to both, 1 000 000 000 000 per request (`MAX_STAKE`), so that every
winning stays a number JavaScript counts exactly.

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

**The shared roulette table** (`/v1/casino/roulette/table`,
`src/casino/tapis.rs`): one table for everyone, in memory, with the same
bets and odds. Each player lays their bets on it and sees those of the
others; one number is drawn for all. A round: bets (the clock starts with
the first bet of the round: 20 s, shorter once every bettor reading the
table is ready), the wheel (6 s; the number is drawn and the stakes are
settled as it starts), the results (5 s), then a new round with a clear
table. Nothing is debited while the bets lie on the table: a player whose
balance no longer covers their bets when the number is drawn plays nothing
(`void`). A player who has not read the table for 45 s leaves it at the
next round. `POST /v1/casino/roulette`, a spin of one's own, stays for the
front ends that still call it.

**Blackjack** (`/v1/casino/blackjack`), several players (`src/casino/salle.rs`).
Three levels (`TABLES` in `src/casino/blackjack.rs`), same rules, different
limits and shoes:

| `table` | Bet | Shoe |
|---|---|---|
| `decouverte` | 1 to 25 | 2 decks |
| `classique` | 10 to 500 | 6 decks |
| `salon-prive` | 100 and up, no ceiling | 8 decks |

A table has 5 seats facing one dealer; several tables run at each level,
in memory. Joining a level seats the player at the fullest table with a seat
for a person, or opens one. Under 3 people, bots fill seats: basic strategy,
pretend money, never in the ledger; a bot gives its seat to a person. A table
with nobody at it closes after 60 s.

A round: bets (15 s, shorter once everyone has bet), the deal (shoe
shuffled for each round; dealt as soon as someone has the table open, even
when only bots have bet, but bots never play for nobody), each seat in turn (20 s for a person, who stands when it runs
out), the dealer (draws to 16, stands on every 17), payouts, 6 s of results.
Hit, stand, or double on the first two cards. Two first cards of the same
value (a ten and a king count) may be split, once: the seat then plays two
hands in turn, each with the bet and its own 20 s, each given a second card
and played as usual, double included; split aces get one card each and
stop, and a 21 on a split hand is not a natural. No insurance. A
natural pays 3 to 2 (rounded down), a win 1 to 1, a tie gives the stake back.
A person who has not read the table for 45 s, or has left, gets up at the
next round.

## 2. Brains

Every stake is debited and every winning credited in
`site.cerveaux_mouvements`, `raison = 'casino'`, in the transaction that
draws the result, the member's row locked (`brains::lock_balance`): a stake
over the balance is refused with 409 `insufficient_brains`.

| Key | Amount |
|---|---|
| `roulette:<spin>:mise` | − total of the bets (`<spin>` is the round at the shared table) |
| `roulette:<spin>:gain` | + what the winning bets give back (stakes included); not written when 0 |
| `blackjack:<hand>:mise` | − the bet |
| `blackjack:<hand>:double` | − the bet again |
| `blackjack:<hand>:split` | − the bet again, for the second hand |
| `blackjack:<hand>:double2` | − the bet again, for a double on the second hand |
| `blackjack:<hand>:gain` | + what the hand gives back (stake included); not written when 0 |
| `blackjack:<hand>:rembourse` | + the stake of a hand the API left in play when it stopped |

A person's hand is a row of `game.casino_blackjack`, written with the bet and
settled at the end of the round; at the next start the API refunds the rows
left in play (`outcome = 'refund'`). After a split the row holds both hands:
`payout` is their sum, `outcome` is `win`, `push` or `lose` by comparing it
to everything staked, and `state.split` has the second hand.

## 3. Endpoints

Game token required (`Authorization: Bearer`), for an account: a guest gets
403. Answers are `{"data": …}`.

- `POST /v1/casino/roulette` `{"bets": [{"kind": "red", "amount": 10}, {"kind": "number", "value": 17, "amount": 5}]}`
  → `{id, number, color, bets: [{kind, value?, amount, payout}], staked, won, balance}`.
- `GET /v1/casino/roulette/table?since=<version>` → the shared table; sits
  the player at it. With `since`, waits up to 8 s for a newer version (long
  polling).
- `POST /v1/casino/roulette/table/bets` `{"bets": [Bet], "ready": false}` →
  the table. The list replaces the player's bets of the round (empty: takes
  them back); `ready` asks for the wheel. 422 `bets` (`not_open` once the
  bets are closed, `too_many`, `too_large`, `bets/<i>` for a bad bet), 409
  `insufficient_brains` over the balance.

  The roulette table: `{round, version, phase: "betting" | "spinning" |
  "results", remaining_ms, number, color, history, players: [{name,
  avatar_url, me, ready, bets: [{kind, value?, amount, payout}], staked, won,
  void}], balance}`. `remaining_ms` is null while no bet lies on the table;
  `number`, `color`, `payout` and `won` are null until the wheel starts;
  `history` has the last 12 numbers, newest first.
- `GET /v1/casino/blackjack` → `{tables: [{slug, min_bet, max_bet, decks, open_tables, people}], seat: {table_id, table} | null, balance}`.
- `POST /v1/casino/blackjack/join` `{"table": "classique"}` → `{table_id, table}`.
- `GET /v1/casino/blackjack/tables/{id}?since=<version>` → the table; with
  `since`, waits up to 8 s for a newer version (long polling). 404 once the
  table is closed or the player no longer sits at it.
- `POST /v1/casino/blackjack/tables/{id}/bet` `{"bet": 20}` → the table; 422
  `bet` (`not_open`, `below_minimum`, `above_maximum`), 409 `insufficient_brains`.
- `POST /v1/casino/blackjack/tables/{id}/action` `{"action": "hit" | "stand" | "double" | "split"}` → the table;
  422 `action` `not_allowed`, 409 `insufficient_brains`.
- `POST /v1/casino/blackjack/tables/{id}/leave`.

The table: `{id, table, version, phase: "betting" | "playing" | "results",
remaining_ms, turn, dealer: {cards, hidden, total, soft}, seats: [Seat | null]
×5, my_seat, actions: ["bet" | "hit" | "stand" | "double" | "split"], balance}`. `Seat`:
`{index, kind: "person" | "bot", name, me, bet, cards: [{rank, suit}], total,
soft, doubled, done, outcome, payout, split, hand}`. `split` is null, or the
second hand once the seat has split: `{cards, total, soft, doubled, done,
outcome, payout}`, the fields of `Seat` being then the first hand's; `bet` is
the bet of each hand. `hand` is the hand being played, 0 or 1. While cards are being played the
dealer shows one card (`hidden: 1`).
