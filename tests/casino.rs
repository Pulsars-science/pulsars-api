//! The shared roulette table (`GET /v1/casino/roulette/table`,
//! `POST /v1/casino/roulette/table/bets`), `docs/contract/casino.md`.
//! One test: the table is one for the whole process.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use chrono::Utc;
use common::{Call, Env, TestMember};
use pulsars_api::auth::token::testing;
use serde_json::{Value, json};

fn token(env: &Env, member: &TestMember) -> String {
    let signer = env.state.config.token_signer.as_ref().unwrap();
    testing::token(
        &signer.key,
        &signer.kid,
        &member.id.to_string(),
        Utc::now().timestamp(),
    )
}

async fn table(env: &Env, token: &str) -> Value {
    let (status, body) = Call::get("/v1/casino/roulette/table")
        .header("authorization", &format!("Bearer {token}"))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].clone()
}

async fn bet(env: &Env, token: &str, body: Value) -> (StatusCode, Value) {
    Call::post("/v1/casino/roulette/table/bets")
        .header("authorization", &format!("Bearer {token}"))
        .json(body)
        .send(&env.app)
        .await
}

async fn casino_movements(env: &Env, user_id: i64) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT cle::text, montant FROM site.cerveaux_mouvements
          WHERE user_id = $1 AND raison = 'casino' ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(&env.owner)
    .await
    .unwrap()
}

fn player<'a>(table: &'a Value, name: &str) -> &'a Value {
    table["players"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("{name} is not at the table: {table}"))
}

#[tokio::test]
async fn two_players_share_the_table_and_the_number() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;
    let bob = env.member().verified().create().await;
    for member in [&ada, &bob] {
        Call::post("/v1/admin/brains/grants")
            .service()
            .member(&admin)
            .json(json!({"pseudo": member.pseudo, "amount": 100}))
            .send(&env.app)
            .await;
    }
    let (ada_token, bob_token) = (token(&env, &ada), token(&env, &bob));

    // Both sit down; nothing on the table, no clock.
    table(&env, &ada_token).await;
    let seen = table(&env, &bob_token).await;
    assert_eq!(seen["phase"], "betting");
    assert_eq!(seen["remaining_ms"], Value::Null);
    assert_eq!(seen["balance"], 100);

    // More than the balance is refused; a guest does not play.
    let (status, body) = bet(
        &env,
        &ada_token,
        json!({"bets": [{"kind": "red", "amount": 101}]}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "insufficient_brains");
    let (status, _) = Call::get("/v1/casino/roulette/table").send(&env.app).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Ada bets on red and on black: whatever comes out but 0, she gets 20 back.
    let (status, body) = bet(
        &env,
        &ada_token,
        json!({"bets": [{"kind": "red", "amount": 10}, {"kind": "black", "amount": 10}], "ready": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Bob sees her bets on the table before laying his own.
    let seen = table(&env, &bob_token).await;
    assert_eq!(seen["phase"], "betting");
    assert_eq!(player(&seen, &ada.pseudo)["staked"], 20);
    assert_eq!(player(&seen, &ada.pseudo)["me"], false);
    assert!(seen["remaining_ms"].as_u64().is_some());
    // Nothing is debited while the bets lie on the table.
    assert!(casino_movements(&env, ada.id).await.is_empty());

    let (status, body) = bet(
        &env,
        &bob_token,
        json!({"bets": [{"kind": "number", "value": 17, "amount": 5}], "ready": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let version = body["data"]["version"].as_u64().unwrap();

    // Everyone is ready: the wheel starts, with one number for both.
    let (_, body) = Call::get(format!("/v1/casino/roulette/table?since={version}"))
        .header("authorization", &format!("Bearer {bob_token}"))
        .send(&env.app)
        .await;
    let for_bob = body["data"].clone();
    assert_eq!(for_bob["phase"], "spinning", "{for_bob}");
    let for_ada = table(&env, &ada_token).await;
    assert_eq!(for_ada["round"], for_bob["round"]);
    assert_eq!(for_ada["number"], for_bob["number"]);
    let number = for_bob["number"].as_u64().unwrap();
    assert!(number <= 36);

    let round = for_bob["round"].as_str().unwrap();
    let ada_won = if number == 0 { 0 } else { 20 };
    let bob_won = if number == 17 { 180 } else { 0 };
    assert_eq!(player(&for_bob, &ada.pseudo)["won"], ada_won);
    assert_eq!(player(&for_bob, &bob.pseudo)["won"], bob_won);
    assert_eq!(for_ada["balance"], 100 - 20 + ada_won);
    assert_eq!(for_bob["balance"], 100 - 5 + bob_won);

    let mut expected = vec![(format!("roulette:{round}:mise"), -20)];
    if ada_won > 0 {
        expected.push((format!("roulette:{round}:gain"), ada_won));
    }
    assert_eq!(casino_movements(&env, ada.id).await, expected);
    assert_eq!(
        casino_movements(&env, bob.id).await[0],
        (format!("roulette:{round}:mise"), -5)
    );

    // The bets are closed while the wheel turns.
    let (status, body) = bet(
        &env,
        &ada_token,
        json!({"bets": [{"kind": "red", "amount": 1}]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}
