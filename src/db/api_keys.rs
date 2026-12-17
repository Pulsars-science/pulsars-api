//! Personal API keys in `site.api_keys`, and the accounts given another
//! limit in `site.api_quotas` (`docs/contract/README.md`, rate limits).
//! Only the SHA-256 of a key is stored; the key itself is shown once, to
//! whoever made it.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// A key as its owner sees it in their list.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct KeyRow {
    pub id: Uuid,
    pub name: String,
    pub prefix: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Whose key a request carries, and the limit of that account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyOwner {
    pub user_id: i64,
    /// The account's own limit, when it was given one.
    pub per_minute: Option<u32>,
}

/// The live keys of `user_id`, newest first.
pub async fn list(pool: &PgPool, user_id: i64) -> Result<Vec<KeyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name::text AS name, prefix::text AS prefix, created_at, last_used_at
           FROM site.api_keys
          WHERE user_id = $1 AND revoked_at IS NULL
          ORDER BY created_at DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Stores a new key of `user_id`, unless the account already has `max` live
/// ones: `None` then.
pub async fn create(
    pool: &PgPool,
    user_id: i64,
    name: &str,
    prefix: &str,
    token_hash: &[u8],
    max: i64,
) -> Result<Option<KeyRow>, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO site.api_keys (id, user_id, name, prefix, token_hash)
         SELECT $1, $2, $3, $4, $5
          WHERE (SELECT count(*) FROM site.api_keys
                  WHERE user_id = $2 AND revoked_at IS NULL) < $6
         RETURNING id, name::text AS name, prefix::text AS prefix, created_at, last_used_at",
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(name)
    .bind(prefix)
    .bind(token_hash)
    .bind(max)
    .fetch_optional(pool)
    .await
}

/// Revokes the key `id` of `user_id`, if it is still live.
pub async fn revoke(pool: &PgPool, user_id: i64, id: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE site.api_keys SET revoked_at = now()
          WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The limit given to `user_id` by hand, if any.
pub async fn quota(pool: &PgPool, user_id: i64) -> Result<Option<u32>, sqlx::Error> {
    let found: Option<i32> =
        sqlx::query_scalar("SELECT per_minute FROM site.api_quotas WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(found.and_then(|n| u32::try_from(n).ok()))
}

/// The owner of the live key of `token_hash`. Its last use is written at
/// most once a minute, so a script's requests cost one write a minute.
pub async fn owner(pool: &PgPool, token_hash: &[u8]) -> Result<Option<KeyOwner>, sqlx::Error> {
    let found: Option<(Uuid, i64, Option<i32>, bool)> = sqlx::query_as(
        "SELECT k.id, k.user_id, q.per_minute,
                (k.last_used_at IS NULL OR k.last_used_at < now() - interval '1 minute')
           FROM site.api_keys k
           LEFT JOIN site.api_quotas q ON q.user_id = k.user_id
          WHERE k.token_hash = $1 AND k.revoked_at IS NULL",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, user_id, per_minute, stale)) = found else {
        return Ok(None);
    };
    if stale {
        sqlx::query("UPDATE site.api_keys SET last_used_at = now() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(Some(KeyOwner {
        user_id,
        per_minute: per_minute.and_then(|n| u32::try_from(n).ok()),
    }))
}
