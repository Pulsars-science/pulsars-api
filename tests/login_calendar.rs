//! The login calendar (`GET /v1/me/login-calendar`, its claims, and the
//! admins' `PUT /v1/admin/login-calendar`), `docs/contract/brains.md` §2.
//! The calendar is one table for every test: those that depend on its days
//! or change them hold `CALENDAR`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use common::{Call, Env, TestMember, codes};
use serde_json::{Value, json};
use tokio::sync::Mutex;

static CALENDAR: Mutex<()> = Mutex::const_new(());

async fn calendar(env: &Env, member: &TestMember) -> Value {
    let (status, body) = Call::get("/v1/me/login-calendar")
        .member(member)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].clone()
}

async fn claim(env: &Env, member: &TestMember) -> Value {
    let (status, body) = Call::post("/v1/me/login-calendar/claims")
        .member(member)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].clone()
}

async fn replace(env: &Env, admin: &TestMember, body: Value) -> (StatusCode, Value) {
    Call::put("/v1/admin/login-calendar")
        .service()
        .member(admin)
        .json(body)
        .send(&env.app)
        .await
}

/// Moves the member's claims `days` days back, as if made then.
async fn age(env: &Env, user_id: i64, days: i32) {
    sqlx::query(
        "UPDATE site.cerveaux_mouvements
            SET created_at = created_at - make_interval(days => $2),
                cle = 'connexion:' || (created_at - make_interval(days => $2))::date
          WHERE user_id = $1 AND raison = 'connexion'",
    )
    .bind(user_id)
    .bind(days)
    .execute(&env.owner)
    .await
    .unwrap();
}

async fn movements(env: &Env, user_id: i64) -> Vec<(String, i64, Value)> {
    sqlx::query_as(
        "SELECT raison::text, montant, details::jsonb
           FROM site.cerveaux_mouvements WHERE user_id = $1 ORDER BY created_at, id",
    )
    .bind(user_id)
    .fetch_all(&env.owner)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_member_takes_one_day_per_day_they_come() {
    let Some(env) = Env::new().await else { return };
    let _calendar = CALENDAR.lock().await;
    let ada = env.member().verified().create().await;

    let before = calendar(&env, &ada).await;
    let days = before["days"].as_array().unwrap().clone();
    assert!(days.len() >= 2, "{before}");
    assert_eq!(days[0]["day"], 1);
    assert_eq!(before["day"], 1);
    assert_eq!(before["claimed_today"], false);
    assert_eq!(before["brains"], 0);
    assert!(before.get("earned").is_none(), "{before}");
    let first = days[0]["amount"].as_i64().unwrap();
    let second = days[1]["amount"].as_i64().unwrap();

    let taken = claim(&env, &ada).await;
    assert_eq!(taken["earned"], first);
    assert_eq!(taken["day"], 1);
    assert_eq!(taken["claimed_today"], true);
    assert_eq!(taken["brains"], first);
    assert_eq!(taken["days"], before["days"]);

    // The same day pays once.
    let again = claim(&env, &ada).await;
    assert_eq!(again["earned"], 0);
    assert_eq!(again["day"], 1);
    assert_eq!(again["brains"], first);
    let after = calendar(&env, &ada).await;
    assert_eq!(after["day"], 1);
    assert_eq!(after["claimed_today"], true);

    // The next day they come, even days later, is day 2.
    age(&env, ada.id, 3).await;
    let later = calendar(&env, &ada).await;
    assert_eq!(later["day"], 2);
    assert_eq!(later["claimed_today"], false);
    let taken = claim(&env, &ada).await;
    assert_eq!(taken["earned"], second);
    assert_eq!(taken["day"], 2);
    assert_eq!(taken["brains"], first + second);

    let rows = movements(&env, ada.id).await;
    assert_eq!(
        rows,
        vec![
            ("connexion".to_owned(), first as i64, json!({"day": 1})),
            ("connexion".to_owned(), second as i64, json!({"day": 2})),
        ]
    );
    let (_, body) = Call::get("/v1/me/brains").member(&ada).send(&env.app).await;
    assert_eq!(body["data"][0]["reason"], "connexion");
}

#[tokio::test]
async fn two_claims_at_once_pay_once() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    let (a, b) = tokio::join!(claim(&env, &ada), claim(&env, &ada));
    let earned = [a["earned"].as_i64().unwrap(), b["earned"].as_i64().unwrap()];
    assert!(earned.contains(&0), "{earned:?}");
    assert_eq!(movements(&env, ada.id).await.len(), 1);
}

#[tokio::test]
async fn the_calendar_starts_again_after_its_last_day() {
    let Some(env) = Env::new().await else { return };
    let _calendar = CALENDAR.lock().await;
    let ada = env.member().verified().create().await;
    let length = calendar(&env, &ada).await["days"].as_array().unwrap().len();
    sqlx::query(
        "INSERT INTO site.cerveaux_mouvements (user_id, montant, raison, cle, details, created_at)
         VALUES ($1, 1, 'connexion', 'connexion:hier', $2, now() - interval '1 day')",
    )
    .bind(ada.id)
    .bind(sqlx::types::Json(json!({"day": length})))
    .execute(&env.owner)
    .await
    .unwrap();
    let state = calendar(&env, &ada).await;
    assert_eq!(state["day"], 1);
    assert_eq!(state["claimed_today"], false);
}

#[tokio::test]
async fn an_admin_replaces_the_calendar() {
    let Some(env) = Env::new().await else { return };
    let _calendar = CALENDAR.lock().await;
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;

    let (status, body) = Call::get("/v1/admin/login-calendar")
        .service()
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let original: Vec<Value> = body["data"]["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| json!({"amount": d["amount"], "name": d["name"]}))
        .collect();
    assert!(!original.is_empty());

    let (status, body) = replace(
        &env,
        &admin,
        json!({"days": [
            {"amount": 7, "name": "  Bienvenue "},
            {"amount": 9},
            {"amount": 400, "name": ""},
        ]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let expected = json!([
        {"day": 1, "amount": 7, "name": "Bienvenue"},
        {"day": 2, "amount": 9, "name": null},
        {"day": 3, "amount": 400, "name": null},
    ]);
    assert_eq!(body["data"]["days"], expected);

    // The members see it and are paid by it.
    assert_eq!(calendar(&env, &ada).await["days"], expected);
    assert_eq!(claim(&env, &ada).await["earned"], 7);

    // A refused body changes nothing.
    for bad in [
        json!({}),
        json!({"days": []}),
        json!({"days": [{"amount": 0}]}),
        json!({"days": [{"amount": 5}, {"amount": 100_001}]}),
        json!({"days": [{"amount": 5, "name": "x".repeat(61)}]}),
        json!({"days": [{"amount": 5, "day": 1}]}),
        json!({"days": vec![json!({"amount": 5}); 61]}),
    ] {
        let (status, body) = replace(&env, &admin, bad.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (_, body) = replace(
        &env,
        &admin,
        json!({"days": [{"amount": 5}, {"amount": 0}]}),
    )
    .await;
    assert_eq!(
        codes(&body),
        [("days[1].amount".to_owned(), "out_of_range".to_owned())]
    );
    assert_eq!(calendar(&env, &ada).await["days"], expected);

    let (status, body) = replace(&env, &admin, json!({"days": original})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_calendar_needs_a_session_and_its_settings_an_admin() {
    let Some(env) = Env::new().await else { return };
    let member = env.member().verified().create().await;

    let (status, _) = Call::get("/v1/me/login-calendar").send(&env.app).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = Call::post("/v1/me/login-calendar/claims")
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = Call::get("/v1/admin/login-calendar")
        .service()
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = Call::get("/v1/admin/login-calendar")
        .service()
        .member(&member)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = replace(&env, &member, json!({"days": [{"amount": 5}]})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
