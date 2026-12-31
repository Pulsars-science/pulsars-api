//! The rows of a chess game (`chess-protocol.md` §4), written at its end
//! in one transaction with the ratings: `game.matches`,
//! `game.match_players`, `game.chess_games`, and `site.game_results` for
//! the accounts (XP). No brains: chess pays none.

use sqlx::PgPool;

use super::SUBJECT;
use super::board::Color;
use super::game::{ChessGame, Final};
use crate::game::ranking::Outcome;
use crate::game::rules::Mode;
use crate::game::store::{self, RatingChange, StartRow};

/// `game.matches.seed` is not null; chess draws nothing.
const SEED: i32 = 1;

pub fn start_row(game: &ChessGame) -> StartRow {
    StartRow {
        id: game.id,
        mode: Mode::Chess.key(),
        ranked: game.ranked,
        subject: SUBJECT,
        rules: game.clock.to_json(),
        seed: SEED,
        created_at: store::timestamp(game.created_at),
        started_at: store::timestamp(game.created_at),
    }
}

/// Writes the end of the game. An aborted one leaves its match row only,
/// with `end_reason = "void"`. Returns the rating changes, White then
/// Black.
pub async fn finish(
    pool: &PgPool,
    game: &ChessGame,
    end: &Final,
) -> Result<[Option<RatingChange>; 2], sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut row = start_row(game);
    let Some(result) = end.result() else {
        row.ranked = false;
        store::write_end(&mut tx, &row, end.ended_at, end.end_reason()).await?;
        tx.commit().await?;
        return Ok([None; 2]);
    };
    store::write_end(&mut tx, &row, end.ended_at, end.end_reason()).await?;

    let mut accounts: Vec<(usize, i64, Outcome)> = [Color::White, Color::Black]
        .into_iter()
        .filter_map(|color| {
            let seat = color.seat();
            let user_id = game.seats()[seat].player.user_id()?;
            Some((seat, user_id, end.outcome(color)))
        })
        .collect();
    let mut changes = [None; 2];
    if game.ranked {
        let updated = store::update_ratings(&mut tx, SUBJECT, 2, accounts.clone()).await?;
        for (slot, change) in changes.iter_mut().zip(updated) {
            *slot = change;
        }
    }

    for color in [Color::White, Color::Black] {
        let seat = color.seat();
        let player = &game.seats()[seat].player;
        let change = changes[seat];
        let outcome = end.outcome(color);
        sqlx::query(
            "INSERT INTO game.match_players
                    (match_id, seat, user_id, guest_name, name, score, correct, answered,
                     answer_time_ms, rank, outcome, rating_before, rating_after)
             VALUES ($1, $2, $3, $4, $5, $6, 0, 0, 0, $7, $8, $9, $10)",
        )
        .bind(game.id)
        .bind(i16::from(color == Color::Black))
        .bind(player.user_id())
        .bind(player.is_guest().then_some(player.name.as_str()))
        .bind(&player.name)
        .bind(i32::from(outcome == Outcome::Win))
        .bind(if outcome == Outcome::Loss { 2i16 } else { 1 })
        .bind(outcome.key())
        .bind(change.map(|c| c.before))
        .bind(change.map(|c| c.after))
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO game.chess_games (match_id, moves, result, reason, final_fen)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(game.id)
    .bind(game.moves_text())
    .bind(result)
    .bind(end.reason.key())
    .bind(game.fen())
    .execute(&mut *tx)
    .await?;

    // In `user_id` order, as a season close locks the accounts. One deleted
    // during the game is skipped.
    accounts.sort_by_key(|(_, user_id, _)| *user_id);
    let ended_at = store::whole_second(end.ended_at);
    for (_, user_id, outcome) in accounts {
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT id FROM site.users WHERE id = $1 FOR KEY SHARE")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_some() {
            store::insert_result(
                &mut tx,
                game.id,
                user_id,
                Mode::Chess,
                game.ranked,
                outcome,
                ended_at,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(changes)
}
