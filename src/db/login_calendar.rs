//! The login calendar (`docs/contract/brains.md` §2): the days of
//! `site.calendrier_connexion` and what a member has taken of them. A claim
//! is a movement of the brains ledger (reason `connexion`, key
//! `connexion:<UTC date>`, details `{"day": n}`): the last one says where
//! the member is, so nothing else is stored.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::PgConnection;

use super::brains;

/// Most days a calendar holds.
pub const DAYS_MAX: usize = 60;
/// Longest name of a day, in characters.
pub const NAME_MAX: usize = 60;

/// A day of the calendar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Day {
    pub day: i32,
    pub amount: i32,
    pub name: Option<String>,
}

/// The days, in order.
pub async fn days(conn: &mut PgConnection) -> Result<Vec<Day>, sqlx::Error> {
    sqlx::query_as(
        "SELECT jour::int AS day, montant AS amount, nom::text AS name
           FROM site.calendrier_connexion ORDER BY jour",
    )
    .fetch_all(conn)
    .await
}

/// Replaces the calendar by `list` (amount and name of day 1, 2…), inside
/// the caller's transaction. Two admins saving together wait for each other.
pub async fn replace(
    conn: &mut PgConnection,
    list: &[(i32, Option<String>)],
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('site.calendrier_connexion'))")
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM site.calendrier_connexion")
        .execute(&mut *conn)
        .await?;
    for (position, (amount, name)) in list.iter().enumerate() {
        let day = i16::try_from(position + 1).unwrap_or(i16::MAX);
        sqlx::query(
            "INSERT INTO site.calendrier_connexion (jour, montant, nom) VALUES ($1, $2, $3)",
        )
        .bind(day)
        .bind(amount)
        .bind(name)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Where a member is in the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The day to take today, or the one taken today.
    pub day: i32,
    pub claimed_today: bool,
}

/// The position on `today` of a member whose last claim was day `last.1`
/// on `last.0`, in a calendar of `length` days: the day after it, day 1
/// after the last day (or when the calendar got shorter), and the same day
/// once taken today. A day missed costs nothing.
pub fn position(last: Option<(NaiveDate, i32)>, today: NaiveDate, length: usize) -> Position {
    let length = i32::try_from(length).unwrap_or(i32::MAX).max(1);
    match last {
        None => Position {
            day: 1,
            claimed_today: false,
        },
        Some((date, day)) if date >= today => Position {
            day: day.clamp(1, length),
            claimed_today: true,
        },
        Some((_, day)) => Position {
            day: if (1..length).contains(&day) {
                day + 1
            } else {
                1
            },
            claimed_today: false,
        },
    }
}

/// The member's last claim: its UTC date and its day.
async fn last_claim(
    conn: &mut PgConnection,
    user_id: i64,
) -> Result<Option<(NaiveDate, i32)>, sqlx::Error> {
    let row: Option<(NaiveDate, Option<i32>)> = sqlx::query_as(
        "SELECT created_at::date, (details::jsonb ->> 'day')::int
           FROM site.cerveaux_mouvements
          WHERE user_id = $1 AND raison = 'connexion'
          ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(date, day)| (date, day.unwrap_or(0))))
}

/// The calendar as `user_id` sees it at `at`.
pub async fn state(
    conn: &mut PgConnection,
    user_id: i64,
    at: DateTime<Utc>,
) -> Result<(Vec<Day>, Position), sqlx::Error> {
    let days = days(&mut *conn).await?;
    let last = last_claim(&mut *conn, user_id).await?;
    let position = position(last, at.date_naive(), days.len());
    Ok((days, position))
}

/// Takes today's day for `user_id`, inside the caller's transaction: the
/// brains earned (0 when today's was taken already, or in an empty
/// calendar), with the calendar after it. The member's row is locked, so
/// two claims of one day pay once. `None` when the account no longer
/// exists.
pub async fn claim(
    conn: &mut PgConnection,
    user_id: i64,
    at: DateTime<Utc>,
) -> Result<Option<(i32, Vec<Day>, Position)>, sqlx::Error> {
    if brains::lock_user(&mut *conn, user_id).await?.is_none() {
        return Ok(None);
    }
    let (days, position) = state(&mut *conn, user_id, at).await?;
    let today = days
        .iter()
        .find(|d| d.day == position.day)
        .filter(|_| !position.claimed_today);
    let Some(today) = today else {
        return Ok(Some((0, days, position)));
    };
    let earned = brains::credit(
        &mut *conn,
        user_id,
        today.amount,
        "connexion",
        &format!("connexion:{}", at.date_naive()),
        json!({"day": today.day}),
        at,
    )
    .await?;
    let position = Position {
        day: position.day,
        claimed_today: true,
    };
    Ok(Some((earned, days, position)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap_or_default()
    }

    fn at(last: Option<(u32, i32)>, today: u32, length: usize) -> (i32, bool) {
        let p = position(last.map(|(d, n)| (date(d), n)), date(today), length);
        (p.day, p.claimed_today)
    }

    #[test]
    fn the_calendar_moves_one_day_per_day_come() {
        assert_eq!(at(None, 10, 30), (1, false));
        assert_eq!(at(Some((10, 1)), 10, 30), (1, true));
        assert_eq!(at(Some((10, 1)), 11, 30), (2, false));
        // A week away costs nothing.
        assert_eq!(at(Some((10, 4)), 18, 30), (5, false));
    }

    #[test]
    fn it_starts_again_after_the_last_day() {
        assert_eq!(at(Some((10, 30)), 10, 30), (30, true));
        assert_eq!(at(Some((10, 30)), 11, 30), (1, false));
    }

    #[test]
    fn a_shorter_calendar_starts_again() {
        assert_eq!(at(Some((10, 12)), 11, 7), (1, false));
        assert_eq!(at(Some((10, 12)), 10, 7), (7, true));
        assert_eq!(at(Some((10, 0)), 11, 7), (1, false));
        assert_eq!(at(None, 10, 0), (1, false));
    }
}
