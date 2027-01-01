//! A bet past 2^31 at the blackjack table without a ceiling
//! (`docs/contract/casino.md`): the hand, the ledger and the balance keep
//! the exact amounts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use chrono::Utc;
use common::{Call, Env};
use pulsars_api::auth::token::testing;
use serde_json::{Value, json};

const BET: i64 = 3_000_000_000;
const START: i64 = 10_000_000_000;

#[tokio::test]
async fn a_bet_of_billions_is_debited_and_paid_in_full() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    sqlx::query(
        "INSERT INTO site.cerveaux_mouvements (user_id, montant, raison, cle, created_at)
         VALUES ($1, $2, 'ajustement', 'ajustement:test', now())",
    )
    .bind(ada.id)
    .bind(START)
    .execute(&env.owner)
    .await
    .unwrap();
    let signer = env.state.config.token_signer.as_ref().unwrap();
    let bearer = format!(
        "Bearer {}",
        testing::token(
            &signer.key,
            &signer.kid,
            &ada.id.to_string(),
            Utc::now().timestamp(),
        )
    );
    let post = async |path: String, body: Value| {
        Call::post(path)
            .header("authorization", &bearer)
            .json(body)
            .send(&env.app)
            .await
    };

    let (status, body) = post(
        "/v1/casino/blackjack/join".into(),
        json!({"table": "salon-prive"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let base = format!(
        "/v1/casino/blackjack/tables/{}",
        body["data"]["table_id"].as_str().unwrap()
    );

    let (status, body) = post(format!("{base}/bet"), json!({"bet": START + 1})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = post(format!("{base}/bet"), json!({"bet": BET})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["balance"], START - BET);

    // Stands when her turn comes, until the hand is written.
    let mut version = body["data"]["version"].as_u64().unwrap();
    let mut hand = None;
    for _ in 0..200 {
        let (status, body) = Call::get(format!("{base}?since={version}"))
            .header("authorization", &bearer)
            .send(&env.app)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        version = body["data"]["version"].as_u64().unwrap();
        if body["data"]["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("stand"))
        {
            post(format!("{base}/action"), json!({"action": "stand"})).await;
        }
        hand = sqlx::query_as::<_, (i64, i64, String)>(
            "SELECT bet, payout, outcome::text FROM game.casino_blackjack
              WHERE user_id = $1 AND ended_at IS NOT NULL",
        )
        .bind(ada.id)
        .fetch_optional(&env.owner)
        .await
        .unwrap();
        if hand.is_some() {
            break;
        }
    }
    let (bet, payout, outcome) = hand.expect("the hand ended");
    assert_eq!(bet, BET);
    let expected = match outcome.as_str() {
        "blackjack" => BET * 5 / 2,
        "win" => BET * 2,
        "push" => BET,
        _ => 0,
    };
    assert_eq!(payout, expected, "{outcome}");

    // The winning is written just after the hand.
    let mut balance = 0;
    for _ in 0..50 {
        balance = sqlx::query_scalar::<_, i64>(
            "SELECT balance FROM site.member_brains WHERE user_id = $1",
        )
        .bind(ada.id)
        .fetch_one(&env.owner)
        .await
        .unwrap();
        if balance == START - BET + expected {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(balance, START - BET + expected, "{outcome}");
}
