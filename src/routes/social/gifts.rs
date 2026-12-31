//! `POST /v1/members/{pseudo}/brain-gifts`: a member gives brains to
//! another, friend or not, knowing only their pseudo
//! (`docs/contract/brains.md` §2). The giver's balance pays: a `don`
//! movement of `-amount` for them, one of `+amount` for the receiver.

use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::{data, invalid, not_found};
use crate::auth::member::Verified;
use crate::db::brains::{self, Gift};
use crate::db::members;
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::routes::auth::limit;
use crate::state::AppState;

/// Gifts per minute per member.
const GIFT_LIMIT: u32 = 20;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GiftBody {
    amount: Option<i64>,
    /// A UUID the front end draws once per gift: sent twice (a retry), it
    /// moves the brains once. Drawn here when absent.
    attempt: Option<String>,
}

#[derive(Debug, Serialize)]
struct Given {
    /// The receiver's pseudo, as stored.
    pseudo: String,
    amount: i32,
    /// The giver's balance after the gift.
    brains: i64,
}

/// Checks the body: 400 `invalid-body` with every field at fault.
fn check(body: &GiftBody) -> Result<(i32, uuid::Uuid), ApiError> {
    let mut errors = Vec::new();
    let amount = body
        .amount
        .filter(|a| (1..=i64::from(brains::GIFT_MAX)).contains(a))
        .and_then(|a| i32::try_from(a).ok());
    if amount.is_none() {
        errors.push(ParameterError::field(
            "amount",
            "out_of_range",
            format!("must be an integer between 1 and {}", brains::GIFT_MAX),
        ));
    }
    let attempt = match body.attempt.as_deref() {
        None => Some(uuid::Uuid::new_v4()),
        Some(raw) => uuid::Uuid::parse_str(raw).ok(),
    };
    if attempt.is_none() {
        errors.push(ParameterError::field(
            "attempt",
            "invalid",
            "must be a UUID",
        ));
    }
    match (amount, attempt) {
        (Some(amount), Some(attempt)) => Ok((amount, attempt)),
        _ => Err(ApiError::InvalidBody(errors)),
    }
}

/// `POST /v1/members/{pseudo}/brain-gifts` `{"amount", "attempt"?}`. The
/// pseudo is matched exactly, else ignoring case when a single account
/// matches. 404 for no such member, 422 `self` for oneself, 409
/// `insufficient_brains` for more than the giver has.
pub async fn give(
    State(state): State<AppState>,
    Verified(me): Verified,
    Path(pseudo): Path<String>,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<GiftBody>,
) -> Result<Response, ApiError> {
    let (amount, attempt) = check(&body)?;
    limit(
        &state,
        "brain-gift",
        &me.id().to_string(),
        GIFT_LIMIT,
        crate::rate_limit::WINDOW_SECS,
    )
    .await?;
    let no_member = || not_found(format!("No member has the pseudo {pseudo:?}."), uri.path());
    let (target, target_pseudo) = members::find_pseudo_loose(&state.db, pseudo.trim())
        .await?
        .ok_or_else(no_member)?;
    if target == me.id() {
        return Err(invalid(
            "pseudo",
            "self",
            "You cannot give brains to yourself.",
        ));
    }

    let mut tx = state.db.begin().await?;
    let gift = brains::gift(
        &mut tx,
        (me.id(), &me.account.pseudo),
        (target, &target_pseudo),
        amount,
        attempt,
        Utc::now(),
    )
    .await?;
    let left = match gift {
        Gift::Given(left) => {
            tx.commit().await?;
            tracing::info!(from = me.id(), to = target, amount, "brains given");
            left
        }
        Gift::Replayed(left) => left,
        // Dropping the transaction takes the debit back.
        Gift::Insufficient(balance) => {
            return Err(ApiError::Conflict {
                reason: "insufficient_brains",
                detail: format!("This gift ({amount}) is more than your balance ({balance})."),
            });
        }
        Gift::Gone => return Err(no_member()),
    };
    Ok(data(
        StatusCode::OK,
        Given {
            pseudo: target_pseudo,
            amount,
            brains: left,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(amount: Option<i64>, attempt: Option<&str>) -> GiftBody {
        GiftBody {
            amount,
            attempt: attempt.map(str::to_owned),
        }
    }

    #[test]
    fn amounts_are_between_1_and_100000() {
        assert!(check(&body(Some(1), None)).is_ok());
        assert!(check(&body(Some(100_000), None)).is_ok());
        for bad in [Some(0), Some(-5), Some(100_001), Some(i64::MAX), None] {
            assert!(check(&body(bad, None)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_attempt_is_a_uuid_when_given() {
        let attempt = uuid::Uuid::new_v4();
        assert_eq!(
            check(&body(Some(3), Some(&attempt.to_string()))).ok(),
            Some((3, attempt))
        );
        assert!(check(&body(Some(3), Some("pas-un-uuid"))).is_err());
    }
}
