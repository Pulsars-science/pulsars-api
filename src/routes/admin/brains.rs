//! `POST /v1/admin/brains/grants`: an admin gives brains to an account
//! (`docs/contract/brains.md` §2), one `ajustement` movement per grant.

use axum::extract::{OriginalUri, State};
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::ok;
use crate::auth::member::AdminMember;
use crate::db::{brains, members};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GrantBody {
    pseudo: Option<String>,
    amount: Option<i64>,
}

#[derive(Debug, Serialize)]
struct Grant {
    /// The account's pseudo, as stored.
    pseudo: String,
    amount: i32,
    /// The account's balance after the grant.
    brains: i64,
}

/// Checks the body: 400 `invalid-body` with every field at fault.
fn check(body: GrantBody) -> Result<(String, i32), ApiError> {
    let mut errors = Vec::new();
    let pseudo = body
        .pseudo
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().count() <= 255)
        .map(str::to_owned);
    if pseudo.is_none() {
        errors.push(ParameterError::field(
            "pseudo",
            "required",
            "must be a non-empty pseudo",
        ));
    }
    let amount = body
        .amount
        .filter(|a| (1..=i64::from(brains::GRANT_MAX)).contains(a))
        .and_then(|a| i32::try_from(a).ok());
    if amount.is_none() {
        errors.push(ParameterError::field(
            "amount",
            "out_of_range",
            format!("must be an integer between 1 and {}", brains::GRANT_MAX),
        ));
    }
    match (pseudo, amount) {
        (Some(pseudo), Some(amount)) => Ok((pseudo, amount)),
        _ => Err(ApiError::InvalidBody(errors)),
    }
}

/// `POST /v1/admin/brains/grants` `{"pseudo", "amount"}`: credits `amount`
/// brains to the account. 404 when no account has that pseudo.
pub async fn grant(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<GrantBody>,
) -> Result<Response, ApiError> {
    let (pseudo, amount) = check(body)?;
    let not_found = || ApiError::NotFound {
        detail: format!("No account has the pseudo '{pseudo}'."),
        instance: Some(uri.path().to_owned()),
    };
    let (user_id, pseudo) = members::find_pseudo_loose(&state.db, &pseudo)
        .await?
        .ok_or_else(not_found)?;

    let mut tx = state.db.begin().await?;
    let credited = brains::grant(&mut tx, user_id, amount, admin.id(), Utc::now())
        .await?
        .ok_or_else(not_found)?;
    let balance = brains::balance(&mut tx, user_id).await?;
    tx.commit().await?;
    tracing::info!(
        admin_id = admin.id(),
        user_id,
        amount = credited,
        "brains granted"
    );
    Ok(ok(Grant {
        pseudo,
        amount: credited,
        brains: balance,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(pseudo: Option<&str>, amount: Option<i64>) -> GrantBody {
        GrantBody {
            pseudo: pseudo.map(str::to_owned),
            amount,
        }
    }

    #[test]
    fn amounts_are_between_1_and_10_million() {
        assert!(check(body(Some("ada"), Some(1))).is_ok());
        assert!(check(body(Some("ada"), Some(10_000_000))).is_ok());
        for bad in [Some(0), Some(-5), Some(10_000_001), Some(i64::MAX), None] {
            assert!(check(body(Some("ada"), bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_pseudo_is_trimmed_and_required() {
        assert_eq!(
            check(body(Some("  ada "), Some(3))).ok(),
            Some(("ada".to_owned(), 3))
        );
        assert!(check(body(Some("   "), Some(3))).is_err());
        assert!(check(body(None, Some(3))).is_err());
    }
}
