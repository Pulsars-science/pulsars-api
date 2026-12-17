//! `/v1/me/api-keys` (`openapi.yaml`, tag `api-keys`): the personal API
//! keys of a member. A key raises the rate limit of whoever sends it
//! (`crate::rate_limit`); it is shown once, here, when it is made.

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::auth::{Caller, empty, limit};
use super::courses::timestamp;
use super::site::{created, not_found, ok};
use crate::auth::api_key;
use crate::auth::member::{Member, Verified};
use crate::db::api_keys::{self, KeyRow};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::journal::{self, Security};
use crate::state::AppState;

/// Live keys one account may have.
pub const MAX_KEYS: i64 = 5;
/// Keys one account may make in an hour.
const CREATE_LIMIT: u32 = 10;
const CREATE_WINDOW_SECS: i64 = 3600;
const NAME_MAX_CHARS: usize = 60;

#[derive(Debug, Serialize)]
pub struct Key {
    pub id: String,
    pub name: String,
    /// The beginning of the key, to tell it from the others.
    pub prefix: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

impl From<KeyRow> for Key {
    fn from(row: KeyRow) -> Self {
        Self {
            id: row.id.to_string(),
            name: row.name,
            prefix: row.prefix,
            created_at: timestamp(row.created_at),
            last_used_at: row.last_used_at.map(timestamp),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Keys {
    /// Requests per minute the account's keys share.
    pub limit_per_minute: u32,
    pub max_keys: i64,
    pub keys: Vec<Key>,
}

#[derive(Debug, Serialize)]
pub struct NewKey {
    /// The key itself: shown now and never again.
    pub key: String,
    #[serde(flatten)]
    pub shown: Key,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CreateBody {
    name: String,
}

/// `GET /v1/me/api-keys`.
pub async fn list(State(state): State<AppState>, member: Member) -> Result<Response, ApiError> {
    let keys = api_keys::list(&state.db, member.id()).await?;
    let quota = api_keys::quota(&state.db, member.id()).await?;
    Ok(ok(Keys {
        limit_per_minute: quota.unwrap_or(state.config.rate_limit_authenticated),
        max_keys: MAX_KEYS,
        keys: keys.into_iter().map(Key::from).collect(),
    }))
}

/// `POST /v1/me/api-keys`: 201 with the key, shown this once.
pub async fn create(
    State(state): State<AppState>,
    Verified(member): Verified,
    caller: Caller,
    Json(body): Json<CreateBody>,
) -> Result<Response, ApiError> {
    let name = body.name.trim();
    let chars = name.chars().count();
    if chars == 0 || chars > NAME_MAX_CHARS || name.chars().any(char::is_control) {
        let (code, detail) = match chars {
            0 => ("required", "is required"),
            n if n > NAME_MAX_CHARS => ("too_long", "must be at most 60 characters"),
            _ => ("invalid", "must not contain control characters"),
        };
        return Err(ApiError::InvalidFields(vec![ParameterError::field(
            "name", code, detail,
        )]));
    }
    limit(
        &state,
        "api-keys",
        &member.id().to_string(),
        CREATE_LIMIT,
        CREATE_WINDOW_SECS,
    )
    .await?;
    let key = api_key::generate()?;
    let row = api_keys::create(
        &state.db,
        member.id(),
        name,
        &api_key::shown(&key),
        &api_key::digest(&key),
        MAX_KEYS,
    )
    .await?
    .ok_or_else(|| ApiError::Conflict {
        reason: "too_many_keys",
        detail: format!("An account has at most {MAX_KEYS} API keys: revoke one first."),
    })?;
    journal::security(
        &state.db,
        Some(member.id()),
        Security::ApiKeyCreated,
        &caller,
        json!({"key_id": row.id.to_string()}),
    )
    .await;
    Ok(created(NewKey {
        key,
        shown: row.into(),
    }))
}

/// `DELETE /v1/me/api-keys/{id}`: the key stops working at once.
pub async fn revoke(
    State(state): State<AppState>,
    member: Member,
    caller: Caller,
    Path(id): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let missing = || not_found(format!("This account has no API key '{id}'."), uri.path());
    let key_id = Uuid::parse_str(&id).map_err(|_| missing())?;
    if !api_keys::revoke(&state.db, member.id(), key_id).await? {
        return Err(missing());
    }
    journal::security(
        &state.db,
        Some(member.id()),
        Security::ApiKeyRevoked,
        &caller,
        json!({"key_id": key_id.to_string()}),
    )
    .await;
    Ok(empty())
}
