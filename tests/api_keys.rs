//! Personal API keys (`src/routes/api_keys.rs`, `src/rate_limit.rs`): a
//! member makes and revokes them, and a request that carries one is counted
//! against the account, with its limit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use common::{Call, Env, TestMember, codes};
use serde_json::{Value, json};

/// The limits of production, which the other tests raise out of the way.
async fn env() -> Option<Env> {
    Env::with(&[
        ("RATE_LIMIT_ANONYMOUS_PER_MINUTE", "60"),
        ("RATE_LIMIT_AUTHENTICATED_PER_MINUTE", "120"),
    ])
    .await
}

async fn new_key(env: &Env, member: &TestMember, name: &str) -> Value {
    let (status, body) = Call::post("/v1/me/api-keys")
        .member(member)
        .json(json!({"name": name}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"].clone()
}

fn with_key(key: &str) -> Call {
    Call::get("/v1/languages").header("authorization", &format!("Bearer {key}"))
}

#[tokio::test]
async fn a_member_makes_lists_and_revokes_keys() {
    let Some(env) = env().await else { return };
    let ada = env.member().verified().create().await;

    let made = new_key(&env, &ada, "  My script ").await;
    let key = made["key"].as_str().unwrap();
    assert!(key.starts_with("pulsars_"), "{key}");
    assert_eq!(key.len(), 51);
    assert_eq!(made["name"], "My script");
    assert_eq!(made["prefix"], &key[..14]);
    assert_eq!(made["last_used_at"], Value::Null);

    // Only the hash is kept: the list never shows the key again.
    let (status, body) = Call::get("/v1/me/api-keys")
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["limit_per_minute"], 120);
    assert_eq!(body["data"]["max_keys"], 5);
    assert_eq!(body["data"]["keys"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"]["keys"][0]["id"], made["id"]);
    assert!(!body.to_string().contains(key));
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM site.api_keys WHERE user_id = $1 AND token_hash = sha256($2::bytea)",
    )
    .bind(ada.id)
    .bind(key.as_bytes())
    .fetch_one(&env.owner)
    .await
    .unwrap();
    assert_eq!(stored, 1);

    // Nobody else revokes it.
    let eve = env.member().verified().create().await;
    let path = format!("/v1/me/api-keys/{}", made["id"].as_str().unwrap());
    let (status, _) = Call::delete(&path).member(&eve).send(&env.app).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = with_key(key).send(&env.app).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = Call::delete(&path).member(&ada).send(&env.app).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = Call::delete(&path).member(&ada).send(&env.app).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = Call::get("/v1/me/api-keys")
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(body["data"]["keys"], json!([]));

    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM site.security_events WHERE user_id = $1 ORDER BY id")
            .bind(ada.id)
            .fetch_all(&env.owner)
            .await
            .unwrap();
    assert_eq!(kinds, ["api_key_created", "api_key_revoked"]);
}

#[tokio::test]
async fn making_a_key_needs_a_verified_account_a_name_and_room() {
    let Some(env) = env().await else { return };

    let (status, _) = Call::post("/v1/me/api-keys")
        .json(json!({"name": "x"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let newcomer = env.member().create().await;
    let (status, _) = Call::post("/v1/me/api-keys")
        .member(&newcomer)
        .json(json!({"name": "x"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let ada = env.member().verified().create().await;
    for (name, code) in [
        ("   ".to_owned(), "required"),
        ("n".repeat(61), "too_long"),
        ("a\nb".to_owned(), "invalid"),
    ] {
        let (status, body) = Call::post("/v1/me/api-keys")
            .member(&ada)
            .json(json!({"name": name}))
            .send(&env.app)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(codes(&body), [("name".to_owned(), code.to_owned())]);
    }

    for n in 0..5 {
        new_key(&env, &ada, &format!("key {n}")).await;
    }
    let (status, body) = Call::post("/v1/me/api-keys")
        .member(&ada)
        .json(json!({"name": "one too many"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "too_many_keys");
}

#[tokio::test]
async fn a_key_is_counted_against_its_account() {
    let Some(env) = env().await else { return };
    let ada = env.member().verified().create().await;
    let first = new_key(&env, &ada, "first").await;
    let second = new_key(&env, &ada, "second").await;
    let (first, second) = (
        first["key"].as_str().unwrap(),
        second["key"].as_str().unwrap(),
    );

    // Without a key: the anonymous limit of the address.
    let (_, headers, _) = Call::get("/v1/languages").send_full(&env.app).await;
    assert_eq!(headers["ratelimit-limit"], "60");

    // With one: 120 a minute, wherever the request comes from, and the keys
    // of an account share the counter.
    let (status, headers, _) = with_key(first).send_full(&env.app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["ratelimit-limit"], "120");
    assert_eq!(headers["ratelimit-remaining"], "119");
    let (_, headers, _) = with_key(second).send_full(&env.app).await;
    assert_eq!(headers["ratelimit-remaining"], "118");

    let (_, body) = Call::get("/v1/me/api-keys")
        .member(&ada)
        .send(&env.app)
        .await;
    assert!(
        body["data"]["keys"][0]["last_used_at"].is_string(),
        "{body}"
    );

    // A key is not a login.
    let (status, _) = Call::get("/v1/me")
        .header("authorization", &format!("Bearer {first}"))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_account_can_be_given_another_limit() {
    let Some(env) = env().await else { return };
    let ada = env.member().verified().create().await;
    let key = new_key(&env, &ada, "small").await;
    let key = key["key"].as_str().unwrap();
    sqlx::query("INSERT INTO site.api_quotas (user_id, per_minute) VALUES ($1, 2)")
        .bind(ada.id)
        .execute(&env.owner)
        .await
        .unwrap();

    let (_, body) = Call::get("/v1/me/api-keys")
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(body["data"]["limit_per_minute"], 2);

    for remaining in ["1", "0"] {
        let (status, headers, _) = with_key(key).send_full(&env.app).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["ratelimit-limit"], "2");
        assert_eq!(headers["ratelimit-remaining"], remaining);
    }
    let (status, headers, body) = with_key(key).send_full(&env.app).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(headers.contains_key("retry-after"));
}

#[tokio::test]
async fn an_unknown_or_revoked_key_is_refused() {
    let Some(env) = env().await else { return };
    let ada = env.member().verified().create().await;
    let made = new_key(&env, &ada, "gone").await;
    let key = made["key"].as_str().unwrap();
    Call::delete(format!("/v1/me/api-keys/{}", made["id"].as_str().unwrap()))
        .member(&ada)
        .send(&env.app)
        .await;

    let never_made = format!("pulsars_{}", "A".repeat(43));
    for bad in [key, never_made.as_str(), "pulsars_short"] {
        let (status, headers, body) = with_key(bad).send_full(&env.app).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{bad}: {body}");
        assert_eq!(
            body["type"],
            "https://api.pulsars.science/problems/api-key-invalid"
        );
        assert!(headers.contains_key("www-authenticate"));
    }
}
