//! `GET` and `PUT /v1/admin/login-calendar`: the admins read and replace
//! the days of the login calendar (`docs/contract/brains.md` §2).

use axum::extract::State;
use axum::response::Response;
use serde::{Deserialize, Serialize};

use super::ok;
use crate::auth::member::AdminMember;
use crate::db::brains::CALENDAR_DAY_MAX;
use crate::db::login_calendar::{self, DAYS_MAX, Day, NAME_MAX};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CalendarBody {
    days: Option<Vec<DayBody>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DayBody {
    amount: Option<i64>,
    name: Option<String>,
}

#[derive(Debug, Serialize)]
struct Calendar {
    days: Vec<Day>,
}

/// Checks the body: 400 `invalid-body` with every field at fault. A blank
/// name is no name.
fn check(body: CalendarBody) -> Result<Vec<(i32, Option<String>)>, ApiError> {
    let days = body.days.unwrap_or_default();
    if days.is_empty() || days.len() > DAYS_MAX {
        return Err(ApiError::InvalidBody(vec![ParameterError::field(
            "days",
            "out_of_range",
            format!("must hold 1 to {DAYS_MAX} days"),
        )]));
    }
    let mut errors = Vec::new();
    let mut list = Vec::with_capacity(days.len());
    for (index, day) in days.into_iter().enumerate() {
        let amount = day
            .amount
            .filter(|a| (1..=i64::from(CALENDAR_DAY_MAX)).contains(a))
            .and_then(|a| i32::try_from(a).ok());
        if amount.is_none() {
            errors.push(ParameterError::field(
                &format!("days[{index}].amount"),
                "out_of_range",
                format!("must be an integer between 1 and {CALENDAR_DAY_MAX}"),
            ));
        }
        let name = day
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        if name.as_ref().is_some_and(|n| n.chars().count() > NAME_MAX) {
            errors.push(ParameterError::field(
                &format!("days[{index}].name"),
                "too_long",
                format!("must be at most {NAME_MAX} characters"),
            ));
        }
        if let Some(amount) = amount {
            list.push((amount, name));
        }
    }
    if errors.is_empty() {
        Ok(list)
    } else {
        Err(ApiError::InvalidBody(errors))
    }
}

/// `GET /v1/admin/login-calendar`: the days, in order.
pub async fn show(
    State(state): State<AppState>,
    AdminMember(_): AdminMember,
) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    let days = login_calendar::days(&mut conn).await?;
    Ok(ok(Calendar { days }))
}

/// `PUT /v1/admin/login-calendar` `{"days": [{"amount", "name"}, …]}`:
/// replaces the calendar, the array's order being the days'. The members
/// keep their place: the day after the one they took last.
pub async fn replace(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Json(body): Json<CalendarBody>,
) -> Result<Response, ApiError> {
    let list = check(body)?;
    let mut tx = state.db.begin().await?;
    login_calendar::replace(&mut tx, &list).await?;
    let days = login_calendar::days(&mut tx).await?;
    tx.commit().await?;
    tracing::info!(
        admin_id = admin.id(),
        days = days.len(),
        "login calendar replaced"
    );
    Ok(ok(Calendar { days }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(days: &[(Option<i64>, Option<&str>)]) -> CalendarBody {
        CalendarBody {
            days: Some(
                days.iter()
                    .map(|(amount, name)| DayBody {
                        amount: *amount,
                        name: name.map(str::to_owned),
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn a_calendar_holds_1_to_60_days() {
        assert!(check(CalendarBody::default()).is_err());
        assert!(check(body(&[])).is_err());
        assert!(check(body(&[(Some(5), None)])).is_ok());
        assert!(check(body(&[(Some(5), None); 60])).is_ok());
        assert!(check(body(&[(Some(5), None); 61])).is_err());
    }

    #[test]
    fn amounts_and_names_are_checked_day_by_day() {
        for bad in [Some(0), Some(-1), Some(100_001), None] {
            assert!(check(body(&[(Some(5), None), (bad, None)])).is_err());
        }
        let long = "x".repeat(61);
        assert!(check(body(&[(Some(5), Some(&long))])).is_err());
        assert_eq!(
            check(body(&[(Some(5), Some("  Bonus ")), (Some(9), Some("  "))])).ok(),
            Some(vec![(5, Some("Bonus".to_owned())), (9, None)])
        );
    }
}
