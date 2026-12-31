//! Brains earned in the languages section (`POST /v1/languages/me/lessons`)
//! and given by an admin (`POST /v1/admin/brains/grants`),
//! `docs/contract/brains.md` §2. Mandarin `hsk-1` comes with the `langues`
//! migration.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::{StatusCode, header};
use chrono::Utc;
use common::{Call, Env, TestMember, codes};
use pulsars_api::auth::token::testing;
use serde_json::{Value, json};

/// A game token for `member`, as `POST /v1/auth/token` issues it.
fn token(env: &Env, member: &TestMember) -> String {
    let signer = env.state.config.token_signer.as_ref().unwrap();
    testing::token(
        &signer.key,
        &signer.kid,
        &member.id.to_string(),
        Utc::now().timestamp(),
    )
}

async fn finish(env: &Env, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut call = Call::post("/v1/languages/me/lessons").json(body);
    if let Some(token) = token {
        call = call.header("authorization", &format!("Bearer {token}"));
    }
    call.send(&env.app).await
}

fn lesson(attempt: uuid::Uuid) -> Value {
    json!({"language": "zh", "level": "hsk-1", "attempt": attempt.to_string()})
}

async fn movements(env: &Env, user_id: i64) -> Vec<(String, String, i32, Value)> {
    sqlx::query_as(
        "SELECT raison::text, cle::text, montant, details::jsonb
           FROM site.cerveaux_mouvements WHERE user_id = $1 ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(&env.owner)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_finished_language_lesson_pays_once_per_attempt() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    let token = token(&env, &ada);
    let attempt = uuid::Uuid::new_v4();

    let (status, headers, body) = Call::post("/v1/languages/me/lessons")
        .json(lesson(attempt))
        .header("authorization", &format!("Bearer {token}"))
        .send_full(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"earned": 5, "brains": 5}));
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");

    // The same attempt again (a retry): nothing more.
    let (status, body) = finish(&env, Some(&token), lesson(attempt)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"earned": 0, "brains": 5}));

    let rows = movements(&env, ada.id).await;
    assert_eq!(
        rows,
        vec![(
            "langue".to_owned(),
            format!("langue:{attempt}"),
            5,
            json!({"language": "zh", "level": "hsk-1"})
        )]
    );

    // The dashboard's history names the reason.
    let (_, body) = Call::get("/v1/me/brains")
        .session(&ada.token)
        .send(&env.app)
        .await;
    assert_eq!(body["data"][0]["reason"], "langue");
}

#[tokio::test]
async fn language_lessons_have_no_daily_cap() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    let token = token(&env, &ada);
    let mut earned = Vec::new();
    for _ in 0..6 {
        let (status, body) = finish(&env, Some(&token), lesson(uuid::Uuid::new_v4())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        earned.push(body["earned"].as_i64().unwrap());
    }
    assert_eq!(earned, vec![5; 6]);
    let (_, body) = finish(&env, Some(&token), lesson(uuid::Uuid::new_v4())).await;
    assert_eq!(body["brains"], 35);
    assert_eq!(movements(&env, ada.id).await.len(), 7);
}

#[tokio::test]
async fn language_lessons_need_a_token_and_a_real_level() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    let token = token(&env, &ada);

    let (status, body) = finish(&env, None, lesson(uuid::Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    let unknown =
        json!({"language": "zh", "level": "hsk-99", "attempt": uuid::Uuid::new_v4().to_string()});
    let (status, body) = finish(&env, Some(&token), unknown).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, body) = finish(
        &env,
        Some(&token),
        json!({"language": "", "level": "hsk-1", "attempt": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let fields: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["parameter"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["language", "attempt"]);

    // A guest's token (no account id) earns nothing.
    let signer = env.state.config.token_signer.as_ref().unwrap();
    let guest = testing::token(
        &signer.key,
        &signer.kid,
        "guest:4f1c",
        Utc::now().timestamp(),
    );
    let (status, _) = finish(&env, Some(&guest), lesson(uuid::Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(movements(&env, ada.id).await.is_empty());
}

#[tokio::test]
async fn the_languages_front_end_may_call_from_a_browser() {
    let Some(env) = Env::new().await else { return };
    let (status, headers, _) = Call::new("OPTIONS", "/v1/languages/me/lessons")
        .origin(common::ORIGIN)
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "authorization,content-type",
        )
        .send_full(&env.app)
        .await;
    assert!(status.is_success(), "{status}");
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], common::ORIGIN);
    let allowed = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(allowed.contains("authorization"), "{allowed}");
}

// --- Grants --------------------------------------------------------------------

async fn grant(env: &Env, admin: &TestMember, body: Value) -> (StatusCode, Value) {
    Call::post("/v1/admin/brains/grants")
        .service()
        .member(admin)
        .json(body)
        .send(&env.app)
        .await
}

#[tokio::test]
async fn an_admin_gives_brains_to_an_account() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;

    let (status, body) = grant(&env, &admin, json!({"pseudo": ada.pseudo, "amount": 50})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"],
        json!({"pseudo": ada.pseudo, "amount": 50, "brains": 50})
    );

    // Any case finds the account; the answer gives its pseudo as stored.
    let (status, body) = grant(
        &env,
        &admin,
        json!({"pseudo": ada.pseudo.to_uppercase(), "amount": 7}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"],
        json!({"pseudo": ada.pseudo, "amount": 7, "brains": 57})
    );

    let rows = movements(&env, ada.id).await;
    assert_eq!(rows.len(), 2);
    for (row, amount) in rows.iter().zip([50, 7]) {
        assert_eq!(row.0, "ajustement");
        assert!(row.1.starts_with("ajustement:"), "{}", row.1);
        assert_eq!(row.2, amount);
        assert_eq!(row.3, json!({"by": admin.id}));
    }
    assert_ne!(rows[0].1, rows[1].1, "every grant has its own key");

    let (_, body) = Call::get("/v1/me/brains")
        .session(&ada.token)
        .send(&env.app)
        .await;
    assert_eq!(body["data"][0]["reason"], "ajustement");
}

#[tokio::test]
async fn grants_refuse_unknown_pseudos_and_bad_amounts() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;

    let (status, body) = grant(
        &env,
        &admin,
        json!({"pseudo": format!("nobody-{}", common::unique()), "amount": 5}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    for amount in [
        json!(0),
        json!(-5),
        json!(10_000_001),
        json!(1.5),
        json!("10"),
    ] {
        let (status, body) = grant(
            &env,
            &admin,
            json!({"pseudo": ada.pseudo, "amount": amount}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{amount}: {body}");
        assert_eq!(
            body["type"],
            "https://api.pulsars.science/problems/invalid-body"
        );
    }
    let (_, body) = grant(&env, &admin, json!({"pseudo": ada.pseudo, "amount": 0})).await;
    assert_eq!(
        codes(&body),
        [("amount".to_owned(), "out_of_range".to_owned())]
    );
    assert!(movements(&env, ada.id).await.is_empty());
}

#[tokio::test]
async fn only_admins_give_brains() {
    let Some(env) = Env::new().await else { return };
    let member = env.member().verified().create().await;
    let body = json!({"pseudo": member.pseudo, "amount": 5});

    let (status, _) = Call::post("/v1/admin/brains/grants")
        .service()
        .json(body.clone())
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = grant(&env, &member, body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(movements(&env, member.id).await.is_empty());
}

// --- Gifts between members -------------------------------------------------------

async fn give(env: &Env, from: &TestMember, pseudo: &str, body: Value) -> (StatusCode, Value) {
    Call::post(format!("/v1/members/{pseudo}/brain-gifts"))
        .service()
        .member(from)
        .json(body)
        .send(&env.app)
        .await
}

#[tokio::test]
async fn a_member_gives_brains_to_another_by_pseudo() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;
    // Not a friend of Ada: a pseudo is enough.
    let bob = env.member().verified().create().await;
    grant(&env, &admin, json!({"pseudo": ada.pseudo, "amount": 50})).await;

    let attempt = uuid::Uuid::new_v4().to_string();
    let gift = json!({"amount": 20, "attempt": attempt});
    let (status, body) = give(&env, &ada, &bob.pseudo.to_uppercase(), gift.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"],
        json!({"pseudo": bob.pseudo, "amount": 20, "brains": 30})
    );

    // The same attempt again (a retry) moves nothing more.
    let (status, body) = give(&env, &ada, &bob.pseudo, gift).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["brains"], 30);

    let key = format!("don:{attempt}");
    let given = movements(&env, ada.id).await;
    assert_eq!(given.len(), 2);
    assert_eq!(
        given[1],
        (
            "don".to_owned(),
            key.clone(),
            -20,
            json!({"to": bob.id, "pseudo": bob.pseudo})
        )
    );
    assert_eq!(
        movements(&env, bob.id).await,
        vec![(
            "don".to_owned(),
            key,
            20,
            json!({"from": ada.id, "pseudo": ada.pseudo})
        )]
    );

    // Each side reads the other's pseudo in their history.
    let (_, body) = Call::get("/v1/me/brains")
        .session(&bob.token)
        .send(&env.app)
        .await;
    assert_eq!(body["data"][0]["reason"], "don");
    assert_eq!(body["data"][0]["amount"], 20);
    assert_eq!(body["data"][0]["pseudo"], ada.pseudo);
}

#[tokio::test]
async fn gifts_refuse_what_the_giver_does_not_have() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;
    let bob = env.member().verified().create().await;
    grant(&env, &admin, json!({"pseudo": ada.pseudo, "amount": 10})).await;

    // More than the balance: nothing moves.
    let (status, body) = give(&env, &ada, &bob.pseudo, json!({"amount": 11})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "insufficient_brains");
    assert_eq!(movements(&env, ada.id).await.len(), 1);
    assert!(movements(&env, bob.id).await.is_empty());

    // Oneself, nobody, a bad amount.
    let (status, body) = give(&env, &ada, &ada.pseudo, json!({"amount": 1})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = give(&env, &ada, "personne-ici", json!({"amount": 1})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for amount in [json!(0), json!(-3), json!(100_001), json!("dix")] {
        let (status, body) = give(&env, &ada, &bob.pseudo, json!({"amount": amount})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    // The whole balance may go; a guest gives nothing.
    let (status, body) = give(&env, &ada, &bob.pseudo, json!({"amount": 10})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["brains"], 0);
    let (status, _) = Call::post(format!("/v1/members/{}/brain-gifts", bob.pseudo))
        .service()
        .json(json!({"amount": 1}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
