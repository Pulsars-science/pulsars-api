# Game protocol: online chess

Chess between two players, arbitrated by the API. It shares the WebSocket,
the authentication, the sessions and the rating code of the flash duels
(`docs/game-protocol.md`, §3.1 and §7); this document only describes what
chess adds. The front end is `pulsars-front/apps/jeux`
(`pulsars.science/jeux/echecs`), which also plays against robots without
the API.

## 1. Vocabulary

| Term | Meaning |
|---|---|
| **clock** | `{"initial": seconds, "increment": seconds}`. Allowed: `60+0`, `180+0`, `180+2`, `300+0`, `300+3`, `600+0`, `600+5`, `900+10`, `1800+0`. Anything else is `bad_request`. |
| **color** | `"white"` or `"black"`. |
| **move** | UCI text: origin and destination squares, plus the promotion piece in lower case: `e2e4`, `e7e8q`, castling as the king's move (`e1g1`). |
| **ply** | Number of half-moves already played in the game (0 before White's first move). |
| **ranked** | A matchmaking game between two accounts. Rooms and guest games are casual. |

## 2. Client → server

Same socket as the duels (`GET /v1/game/ws`), after `auth`.

| Type | Fields | Effect |
|---|---|---|
| `chess.queue.join` | `clock` | Enter chess matchmaking for this clock. Accounts are paired with accounts (ranked), guests with guests (casual), as for the duels. Colors are drawn at random. |
| `chess.queue.leave` | | Leave matchmaking. |
| `chess.room.create` | `clock`, `color` (`"white"`, `"black"` or `"random"`: the creator's color) | Create a private room; answers `chess.room.state`. |
| `chess.room.join` | `code` | Join a room. The game starts at once (the room holds two players). |
| `chess.room.leave` | | Leave a room that has not started (it closes). |
| `chess.move` | `game_id`, `ply`, `move` | Play a move. `ply` must be the current ply and it must be the sender's turn. |
| `chess.resign` | `game_id` | Resign. |
| `chess.draw.offer` | `game_id` | Offer a draw (once per own move: a new offer needs a move of the offerer in between). |
| `chess.draw.accept` | `game_id` | Accept the opponent's pending offer. |
| `chess.draw.decline` | `game_id` | Decline it. Playing a move also declines it. |

A player has one live activity at a time across duels and chess: joining a
chess queue or room while in a duel queue, room or match (or the reverse) is
`already_playing`; `chess.queue.join` for the clock one already waits in
keeps the place.

## 3. Server → client

| Type | Fields |
|---|---|
| `chess.queue.joined` | `clock`, `ranked` |
| `chess.queue.waiting` | `seconds` (every 5 s) |
| `chess.queue.left` | |
| `chess.room.state` | `code`, `clock`, `color` (the creator's choice) |
| `chess.room.closed` | `reason` (`left`, `expired`) |
| `chess.game.start` | `game_id`, `ranked`, `clock`, `color` (yours), `white` and `black`: `{name, user_id\|null, guest, rating\|null}`, `fen` (current position), `moves` (UCI list so far), `ply`, `white_ms`, `black_ms` (remaining), `draw_offer` (`null`, `"white"` or `"black"`), `server_time` (Unix ms), `resumed` |
| `chess.moved` | `game_id`, `ply` (after the move), `move`, `san`, `fen`, `white_ms`, `black_ms`, `server_time`. Sent to both players, the mover included. |
| `chess.draw.offered` | `game_id`, `by` (color) |
| `chess.draw.declined` | `game_id` |
| `chess.game.end` | `game_id`, `result` (`"white"`, `"black"`, `"draw"`), `reason`, `ranked`, `white_ms`, `black_ms`, `ratings`: `null` or `{"white": {"before", "after"}, "black": {"before", "after"}}` |
| `player.disconnected` | `game_id`, `color`, `grace_until` (Unix ms) |
| `player.reconnected` | `game_id`, `color` |

`error` codes besides those of the duels: `illegal_move` (the move is not
legal, or `ply` is stale, or it is not the sender's turn), `room_not_found`,
`room_full`.

`reason` of `chess.game.end`: `checkmate`, `resign`, `timeout`, `stalemate`,
`repetition`, `fifty-moves`, `insufficient`, `agreement`, `abandon`,
`aborted`.

## 4. A game

- **Start**: clocks start with White's first move: before it, White has 30 s
  to move, then Black has 30 s for the first reply; past that the game is
  `aborted` (no result, no rating, nothing stored but the match row with
  `end_reason = "void"`).
- **Clock**: the mover's clock runs from the previous move (server time) to
  the reception of the move; the increment is added after the move. A flag
  fall ends the game: `timeout`, a loss for the player out of time — or a
  draw when the opponent has no mating material (a lone king, king and
  bishop, king and knight).
- **Rules**: the server validates every move with its own move generator
  (`src/game/chess/`, perft-tested). The game ends at once on checkmate,
  stalemate, threefold repetition (same position, side to move, castling
  rights and en passant possibility), 50 moves without a capture or a pawn
  move (100 plies), and insufficient material (king v king, king and one
  minor piece v king, kings and bishops all on squares of one color).
- **Disconnection**: the clock keeps running. The player has 60 s
  (`grace_until`) to reconnect, then loses by `abandon`. On reconnection the
  server sends `chess.game.start` with `resumed: true`.
- **Rating**: Glicko-2 as in the duels, under the subject key `chess` (one
  rating for every clock). `GET /v1/game/leaderboard?subject=chess` and
  `/v1/game/me` list it like the other subjects.
- **Storage**: a `game.matches` row with `mode = "chess"`, `subject =
  "chess"`, `rules` = the clock; two `game.match_players` rows (seat 0 =
  White, seat 1 = Black; `score` 1 for a win, 0 otherwise; `outcome` `win`,
  `loss`, `draw`); and a `game.chess_games` row: `match_id`, `moves` (UCI,
  space-separated), `result`, `reason`, `final_fen`.

## 5. Out of scope for now

Spectators, rematch offers, takebacks, premoves (a client matter), game
history endpoints, brains rewards and seasons for chess.

## 6. Implementation notes

Built on 2026-12-31 (`src/game/chess/`, and the hub, sessions and ratings
of the duels). Choices the text above leaves open, and the few additions:

- **An aborted game** has no result: `chess.game.end` carries
  `"result": null`, `ranked: false`, `ratings: null`. Only its
  `game.matches` row is written (`end_reason = "void"`, `ranked` false): no
  `match_players`, so `/v1/game/me` does not list it.
- **`end_reason`** of `game.matches` (and of `/v1/game/me`) keeps the duels'
  values: `completed` for `checkmate`, `stalemate`, `repetition`,
  `fifty-moves`, `insufficient` and `agreement`; `timeout`; `forfeit` for
  `resign` and `abandon`; `void` for `aborted`. The exact reason is in
  `game.chess_games.reason`. `outcome` is never `forfeit`: who resigns or
  leaves has a `loss`.
- **First moves**: White's first move costs no time, Black's first reply
  does. The increment is added after every move, the first ones included.
  Resigning or agreeing to a draw is possible before the first moves, and
  counts.
- **`fen`**: the en passant square is written only when the capture is
  legal, which is also the "en passant possibility" of the threefold
  repetition. `1. e4` therefore gives `… b KQkq - 0 1`.
- **Moves**: a `move` that is not UCI text is `illegal_move`, as is a
  promotion without its piece. A move received after the flag fell is not
  answered: `chess.game.end` (`timeout`) follows.
- **Draw offers**: `chess.draw.offered` and `chess.draw.declined` go to both
  players. An offer stays open through the offerer's own move; when the
  opponent's move declines it, `chess.draw.declined` comes just before
  `chess.moved`. Offering while the opponent's offer is open accepts it. A
  second offer without a move in between, and accepting or declining
  without an offer, are `not_allowed`.
- **`game_id`**: `not_allowed` when the sender is not playing that game.
  The duels' `answer` and `match.leave` are `not_allowed` too during a chess
  game.
- **Queue and room**: `chess.room.create` and `chess.room.join` leave the
  chess queue and send `chess.queue.left`; `chess.queue.join` for another
  clock changes queue. `chess.queue.leave` and `chess.room.leave` always
  answer, even when there was nothing to leave.
- **Rooms** close when their creator disconnects, as those of the duels, and
  `expired` after 30 minutes. While the game lasts the code is `room_full`,
  then `room_not_found`. The creator joining their own room gets its state
  again. Joining sends no `chess.room.state`, only `chess.game.start`.
- **Ratings** are shown in `chess.game.start` in ranked games only. `ratings`
  is also `null` in `chess.game.end` if the database could not record the
  game.
- **Reconnection**: after `chess.game.start` (`resumed: true`) comes
  `player.disconnected` for the opponent if they are away. If both players
  are away, the first whose 60 s run out loses. A new session of the same
  account while still connected gets the game too, without
  `player.disconnected`. `player.disconnected` and `player.reconnected` have
  the names of the duels' messages, with `game_id` and `color` instead of
  `match_id` and `seat`.
- **XP**: a finished game writes a `site.game_results` row (`mode` `chess`)
  for each account, casual games included, as a duel does: the same XP (3,
  and 5 for a win, within 30 a day). The activity journal lists it as a
  `game`, the site's statistics under `autre`. No brains.
- **Seasons**: chess is not a season subject: no standings, no decay.
- **Admin statistics** (`/v1/game/admin/stats`): chess games have their own
  `chess` count in `live.matches` and `daily`, and are part of
  `matches_started`, `ranked`, `void`, `forfeit`, `accounts` and `guests`.
  `subjects`, `rules`, `quality` and `ratings.by_subject` stay those of the
  duels; `ratings.players` counts anyone with a rating.
- **Shutdown**: games in progress when the API stops are lost, as duels are.
