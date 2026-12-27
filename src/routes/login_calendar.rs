//! The member's login calendar (`docs/contract/brains.md` §2): one day to
//! take per UTC day they come, paid in brains.

use axum::extract::{OriginalUri, State};
use axum::response::Response;
use chrono::Utc;
use serde::Serialize;

use super::site::ok;
use crate::auth::member::Member;
use crate::db::login_calendar::{self, Day, Position};
use crate::db::{brains, members};
use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Serialize)]
struct Calendar {
    /// What the claim paid: only in the answer to a claim.
    #[serde(skip_serializing_if = "Option::is_none")]
    earned: Option<i32>,
    days: Vec<Day>,
    /// The day to take today, or the one taken today.
    day: i32,
    claimed_today: bool,
    /// The member's balance.
    brains: i64,
}

impl Calendar {
    fn new(earned: Option<i32>, days: Vec<Day>, position: Position, brains: i64) -> Self {
        Self {
            earned,
            days,
            day: position.day,
            claimed_today: position.claimed_today,
            brains,
        }
    }
}

/// `GET /v1/me/login-calendar`: the days and where the member is.
pub async fn show(State(state): State<AppState>, member: Member) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (days, position) = login_calendar::state(&mut conn, member.id(), Utc::now()).await?;
    let balance = members::brains(&state.db, member.id()).await?;
    Ok(ok(Calendar::new(None, days, position, i64::from(balance))))
}

/// `POST /v1/me/login-calendar/claims`: takes today's day. `earned` is 0
/// when it was taken already.
pub async fn claim(
    State(state): State<AppState>,
    member: Member,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let mut tx = state.db.begin().await?;
    let (earned, days, position) = login_calendar::claim(&mut tx, member.id(), Utc::now())
        .await?
        .ok_or_else(|| ApiError::NotFound {
            detail: "This account no longer exists.".to_owned(),
            instance: Some(uri.path().to_owned()),
        })?;
    let balance = brains::balance(&mut tx, member.id()).await?;
    tx.commit().await?;
    Ok(ok(Calendar::new(Some(earned), days, position, balance)))
}
