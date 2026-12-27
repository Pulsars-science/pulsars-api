//! Certifications, certificates and the two exercise types they came with
//! (`src/routes/certifications.rs`, `admin/certifications.rs`,
//! `practice.rs`): `docs/contract/certifications.md`.
//!
//! Every test plants its own published course and removes it at the end,
//! with its certifications: test binaries run one after the other, so the
//! lists the other tests count never see them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use common::{Call, Env, TestMember, codes, unique};
use serde_json::{Value, json};

/// A published course of one chapter: two lessons and four graded
/// exercises (a QCM, a short answer, pairs, a program) plus a free answer.
struct Course {
    slug: String,
    lessons: Vec<i64>,
    qcm: i64,
    short: i64,
    pairs: i64,
    code: i64,
}

async fn course(env: &Env, author: &TestMember) -> Course {
    let slug = format!("certif-{}", unique());
    let course_id: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.courses (titre, slug, description, theme, difficulte, auteur_id,
                                      statut, published_at, created_at, updated_at)
         VALUES ($1, $1, 'Un cours planté par un test.', 'Finance – Probabilités', 'debutant', $2,
                 'publie', '2026-01-01 00:00:00', '2026-01-01 00:00:00', '2026-01-01 00:00:00')
         RETURNING id",
    )
    .bind(&slug)
    .bind(author.id)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    let chapter: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.chapters (course_id, titre, ordre) VALUES ($1, 'Chapitre', 1)
         RETURNING id",
    )
    .bind(course_id)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    let mut lessons = Vec::new();
    for n in 1..=2 {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO contenu.lessons (chapter_id, titre, slug, contenu_md, ordre)
             VALUES ($1, 'Leçon', $2, 'Texte.', $3::smallint) RETURNING id",
        )
        .bind(chapter)
        .bind(format!("lecon-{n}"))
        .bind(n)
        .fetch_one(&env.owner)
        .await
        .unwrap();
        lessons.push(id);
    }
    let exercise = |kind: &'static str, data: Value, order: i32| {
        let owner = env.owner.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO contenu.exercises (chapter_id, type, titre, question_md, donnees,
                                                solution_md, ordre)
                 VALUES ($1, $2, 'Exercice', 'Question ?', $3::jsonb::json, 'SOLUTION-MARKER', $4::smallint)
                 RETURNING id",
            )
            .bind(chapter)
            .bind(kind)
            .bind(data)
            .bind(order)
            .fetch_one(&owner)
            .await
            .unwrap()
        }
    };
    let qcm = exercise(
        "qcm",
        json!({"options": [{"id": "a", "texte": "Un"}, {"id": "b", "texte": "Deux"}], "correctes": ["b"]}),
        1,
    )
    .await;
    let short = exercise("reponse_courte", json!({"acceptees": ["0,5", "1/2"]}), 2).await;
    let pairs = exercise(
        "paires",
        json!({
            "gauche": [{"id": "g1", "texte": "Bid"}, {"id": "g2", "texte": "Ask"}],
            "droite": [{"id": "d1", "texte": "Prix de vente"}, {"id": "d2", "texte": "Prix d'achat"}],
            "correctes": {"g1": "d2", "g2": "d1"}
        }),
        3,
    )
    .await;
    let code = exercise(
        "code",
        json!({"langage": "python", "code_depart": "# Affiche la moyenne\n", "sorties": ["3.5"]}),
        4,
    )
    .await;
    exercise("reponse_libre", json!(null), 5).await;
    sqlx::query(
        "INSERT INTO contenu.contenu_translations (traduisible_type, traduisible_id, langue, champs,
                                                   source_hash, created_at, updated_at)
         VALUES ('exercise', $1, 'en', $2::jsonb::json, 'x', now(), now())",
    )
    .bind(pairs)
    .bind(json!({
        "titre": "Exercise", "question_md": "Question?",
        "gauche": {"g1": "Bid (en)"}, "droite": {"d1": "Selling price"}
    }))
    .execute(&env.owner)
    .await
    .unwrap();
    Course {
        slug,
        lessons,
        qcm,
        short,
        pairs,
        code,
    }
}

/// Removes a planted course (its chapters, lessons, exercises, attempts and
/// progress go with it) and the certifications of a test, certificates first.
async fn remove(env: &Env, course: &Course, certifications: &[&str]) {
    let slugs: Vec<String> = certifications.iter().map(|&s| s.to_owned()).collect();
    for sql in [
        "DELETE FROM site.certificats WHERE certification_id IN
             (SELECT id FROM contenu.certifications WHERE slug = ANY($1))",
        "DELETE FROM contenu.certifications WHERE slug = ANY($1)",
    ] {
        sqlx::query(sql)
            .bind(&slugs)
            .execute(&env.owner)
            .await
            .unwrap();
    }
    sqlx::query(
        "DELETE FROM contenu.contenu_translations t
          WHERE t.traduisible_type = 'exercise' AND t.traduisible_id IN (
              SELECT e.id FROM contenu.exercises e
                JOIN contenu.chapters ch ON ch.id = e.chapter_id
                JOIN contenu.courses c ON c.id = ch.course_id WHERE c.slug = $1)",
    )
    .bind(&course.slug)
    .execute(&env.owner)
    .await
    .unwrap();
    sqlx::query("DELETE FROM contenu.courses WHERE slug = $1")
        .bind(&course.slug)
        .execute(&env.owner)
        .await
        .unwrap();
}

async fn attempt(env: &Env, member: &TestMember, id: i64, body: Value) -> (StatusCode, Value) {
    Call::post(format!("/v1/exercises/{id}/attempts"))
        .member(member)
        .json(body)
        .send(&env.app)
        .await
}

async fn complete(env: &Env, member: &TestMember, lesson: i64) {
    let (status, body) = Call::put(format!("/v1/me/lessons/{lesson}/completion"))
        .member(member)
        .json(json!({"completed": true}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn body(title: &str, courses: &[&str]) -> Value {
    json!({
        "title": {"fr": title, "en": format!("{title} (en)")},
        "description": {"fr": "Une certification plantée par un test, assez longue."},
        "threshold": 75,
        "courses": courses,
    })
}

/// A published certification of `courses`, by its slug.
async fn certification(env: &Env, admin: &TestMember, courses: &[&str]) -> String {
    let title = format!("Certification {}", unique());
    let (status, created) = Call::post("/v1/admin/certifications")
        .member(admin)
        .json(body(&title, courses))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let slug = created["data"]["slug"].as_str().unwrap().to_owned();
    let (status, published) = Call::post(format!("/v1/admin/certifications/{slug}/publish"))
        .member(admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{published}");
    slug
}

#[tokio::test]
async fn pairs_and_programs_are_shown_without_their_answer_and_graded() {
    let Some(env) = Env::new().await else { return };
    let ada = env.member().verified().create().await;
    let course = course(&env, &ada).await;

    // Pairs: both columns, never which goes with which.
    let (status, shown) = Call::get(format!("/v1/exercises/{}", course.pairs))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["data"]["type"], "paires");
    assert_eq!(
        shown["data"]["pairs"],
        json!({
            "left": [{"id": "g1", "text": "Bid"}, {"id": "g2", "text": "Ask"}],
            "right": [{"id": "d1", "text": "Prix de vente"}, {"id": "d2", "text": "Prix d'achat"}],
        })
    );
    assert_eq!(shown["data"]["options"], Value::Null);
    assert_eq!(shown["data"]["code"], Value::Null);
    assert!(!shown.to_string().contains("correctes"), "{shown}");

    // Translated text by text, the original where a text is missing.
    let (_, english) = Call::get(format!("/v1/exercises/{}?lang=en", course.pairs))
        .send(&env.app)
        .await;
    assert_eq!(
        english["data"]["pairs"],
        json!({
            "left": [{"id": "g1", "text": "Bid (en)"}, {"id": "g2", "text": "Ask"}],
            "right": [{"id": "d1", "text": "Selling price"}, {"id": "d2", "text": "Prix d'achat"}],
        })
    );

    let (status, wrong) = attempt(
        &env,
        &ada,
        course.pairs,
        json!({"pairs": {"g1": "d1", "g2": "d2"}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{wrong}");
    assert_eq!(wrong["data"]["correct"], false);
    assert_eq!(wrong["rewards"]["xp"], Value::Null);
    let (_, right) = attempt(
        &env,
        &ada,
        course.pairs,
        json!({"pairs": {"g2": "d1", "g1": "d2"}}),
    )
    .await;
    assert_eq!(right["data"]["correct"], true);
    assert_eq!(right["rewards"]["xp"], 8);
    let (_, mine) = Call::get(format!("/v1/me/exercises/{}", course.pairs))
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(
        mine["data"]["last_attempt"]["answer"],
        json!({"pairs": {"g1": "d2", "g2": "d1"}})
    );
    let (status, refused) = attempt(&env, &ada, course.pairs, json!({"pairs": {}})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        codes(&refused),
        [("pairs".to_owned(), "required".to_owned())]
    );

    // A program: its language and starting code, never the output expected.
    let (_, shown) = Call::get(format!("/v1/exercises/{}", course.code))
        .send(&env.app)
        .await;
    assert_eq!(
        shown["data"]["code"],
        json!({"language": "python", "starter": "# Affiche la moyenne\n"})
    );
    assert!(!shown.to_string().contains("sorties"), "{shown}");
    assert!(!shown.to_string().contains("3.5"), "{shown}");

    let (_, wrong) = attempt(
        &env,
        &ada,
        course.code,
        json!({"code": "print(3)", "output": "3\n"}),
    )
    .await;
    assert_eq!(wrong["data"]["correct"], false);
    let (_, right) = attempt(
        &env,
        &ada,
        course.code,
        json!({"code": "print(7 / 2)", "output": "3.5\n"}),
    )
    .await;
    assert_eq!(right["data"]["correct"], true);
    assert_eq!(right["data"]["solution_md"], "SOLUTION-MARKER");
    let (_, mine) = Call::get(format!("/v1/me/exercises/{}", course.code))
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(
        mine["data"]["last_attempt"]["answer"],
        json!({"code": "print(7 / 2)", "output": "3.5\n"})
    );
    let (status, refused) = attempt(&env, &ada, course.code, json!({"output": "3.5"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        codes(&refused),
        [("code".to_owned(), "required".to_owned())]
    );

    // The catalogue filters on the new types.
    let (status, page) = Call::get(format!("/v1/exercises?course={}&type=paires", course.slug))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["data"].as_array().unwrap().len(), 1);
    remove(&env, &course, &[]).await;
}

#[tokio::test]
async fn admins_write_publish_and_delete_certifications() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let course = course(&env, &admin).await;
    let title = format!("Trading quantitatif {}", unique());

    // Every field at fault is named.
    let (status, refused) = Call::post("/v1/admin/certifications")
        .member(&admin)
        .json(json!({
            "title": {"en": "English only", "xx": "?"},
            "description": {"fr": "Court"},
            "threshold": 120,
            "courses": ["no-such-course"],
        }))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        codes(&refused),
        [
            ("title.xx".to_owned(), "invalid".to_owned()),
            ("title.fr".to_owned(), "required".to_owned()),
            ("description.fr".to_owned(), "too_short".to_owned()),
            ("threshold".to_owned(), "too_large".to_owned()),
            ("courses[0]".to_owned(), "unknown".to_owned()),
        ]
    );

    // Created as a draft: nobody else sees it, and it cannot be published empty.
    let (status, created) = Call::post("/v1/admin/certifications")
        .member(&admin)
        .json(body(&title, &[]))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let slug = created["data"]["slug"].as_str().unwrap().to_owned();
    assert_eq!(created["data"]["status"], "brouillon");
    assert_eq!(created["data"]["publishable"], false);
    assert_eq!(created["data"]["title"]["fr"], title);
    let (status, _) = Call::get(format!("/v1/certifications/{slug}"))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, refused) = Call::post(format!("/v1/admin/certifications/{slug}/publish"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(codes(&refused), [(String::new(), "no_courses".to_owned())]);

    // With a course: publishable, published, listed.
    let (status, updated) = Call::put(format!("/v1/admin/certifications/{slug}"))
        .member(&admin)
        .json(body(&title, &[&course.slug, &course.slug]))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["data"]["course_count"], 1);
    assert_eq!(updated["data"]["courses"][0]["slug"], course.slug);
    assert_eq!(updated["data"]["courses"][0]["lesson_count"], 2);
    assert_eq!(updated["data"]["threshold"], 75);
    let (status, published) = Call::post(format!("/v1/admin/certifications/{slug}/publish"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{published}");
    assert_eq!(published["data"]["status"], "publie");

    let (status, list) = Call::get("/v1/certifications?lang=en").send(&env.app).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let listed = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["slug"] == slug.as_str())
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(listed["title"], format!("{title} (en)"));
    assert_eq!(listed["course_count"], 1);
    assert_eq!(listed["lesson_count"], 2);
    assert_eq!(listed["exercise_count"], 5);
    assert_eq!(listed["threshold"], 75);
    let (_, all) = Call::get("/v1/admin/certifications")
        .member(&admin)
        .send(&env.app)
        .await;
    assert!(
        all["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["slug"] == slug.as_str())
    );

    // Back to a draft, then deleted.
    let (status, _) = Call::post(format!("/v1/admin/certifications/{slug}/unpublish"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = Call::delete(format!("/v1/admin/certifications/{slug}"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = Call::get(format!("/v1/admin/certifications/{slug}"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    remove(&env, &course, &[&slug]).await;
}

#[tokio::test]
async fn a_member_takes_a_signed_certificate_once_everything_is_done() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let ada = env.member().verified().create().await;
    let course = course(&env, &admin).await;
    let slug = certification(&env, &admin, &[&course.slug]).await;
    let page = format!("/v1/certifications/{slug}");
    let take = format!("/v1/certifications/{slug}/certificate");

    // A visitor sees the courses, no progress.
    let (status, shown) = Call::get(&page).send(&env.app).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["data"]["progress"], Value::Null);
    assert_eq!(shown["data"]["courses"][0]["slug"], course.slug);

    // Nothing done: not eligible. Four graded exercises at 75 %: three.
    let (_, shown) = Call::get(&page).member(&ada).send(&env.app).await;
    assert_eq!(
        shown["data"]["progress"],
        json!({
            "courses_completed": 0, "courses_total": 1,
            "exercises_solved": 0, "exercises_graded": 4, "exercises_required": 3,
            "eligible": false, "certificate": null,
        })
    );
    let (status, refused) = Call::post(&take)
        .member(&ada)
        .json(json!({"name": "Ada Lovelace"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["reason"], "not_eligible");

    // Every lesson, two exercises: still one short.
    for lesson in &course.lessons {
        complete(&env, &ada, *lesson).await;
    }
    attempt(&env, &ada, course.qcm, json!({"options": ["b"]})).await;
    attempt(&env, &ada, course.short, json!({"text": "1/2"})).await;
    let (_, shown) = Call::get(&page).member(&ada).send(&env.app).await;
    assert_eq!(shown["data"]["courses"][0]["completed"], true);
    assert_eq!(shown["data"]["progress"]["courses_completed"], 1);
    assert_eq!(shown["data"]["progress"]["exercises_solved"], 2);
    assert_eq!(shown["data"]["progress"]["eligible"], false);

    attempt(
        &env,
        &ada,
        course.pairs,
        json!({"pairs": {"g1": "d2", "g2": "d1"}}),
    )
    .await;
    let (_, shown) = Call::get(&page).member(&ada).send(&env.app).await;
    assert_eq!(shown["data"]["progress"]["eligible"], true);

    // The name is asked, on one line.
    let (status, refused) = Call::post(&take)
        .member(&ada)
        .json(json!({"name": " "}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        codes(&refused),
        [("name".to_owned(), "required".to_owned())]
    );

    let (status, taken) = Call::post(&take)
        .member(&ada)
        .json(json!({"name": "  Ada\nLovelace "}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{taken}");
    let certificate = &taken["data"];
    let code = certificate["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 12);
    assert_eq!(certificate["name"], "Ada Lovelace");
    assert_eq!(certificate["status"], "valid");
    assert_eq!(certificate["certification"]["slug"], slug);
    assert_eq!(certificate["signature"]["algorithm"], "Ed25519");
    assert_eq!(certificate["signature"]["check"], "valid");
    assert_eq!(
        certificate["verify_url"],
        format!("https://pulsars.science/certificats/{code}")
    );
    let message = certificate["signature"]["message"].as_str().unwrap();
    let lines: Vec<&str> = message.lines().collect();
    assert_eq!(lines.len(), 6, "{message}");
    assert_eq!(lines[0], "pulsars-certificate-v1");
    assert_eq!(lines[1], code);
    assert_eq!(lines[2], slug);
    assert_eq!(lines[3], "Ada Lovelace");
    assert_eq!(lines[4], certificate["title"].as_str().unwrap());
    assert_eq!(lines[5], certificate["issued_at"].as_str().unwrap());

    // Asked again: the same one, whatever the name sent.
    let (status, again) = Call::post(&take)
        .member(&ada)
        .json(json!({"name": "Someone Else"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["data"]["code"], code.as_str());
    assert_eq!(again["data"]["name"], "Ada Lovelace");
    let (_, mine) = Call::get("/v1/me/certificates")
        .member(&ada)
        .send(&env.app)
        .await;
    assert_eq!(mine["data"].as_array().unwrap().len(), 1);
    let (_, shown) = Call::get(&page).member(&ada).send(&env.app).await;
    assert_eq!(
        shown["data"]["progress"]["certificate"]["code"],
        code.as_str()
    );

    // Anyone holding the code checks it, however it is typed.
    let typed = format!(
        "{}-{}-{}",
        code[..4].to_lowercase(),
        &code[4..8],
        &code[8..]
    );
    let (status, checked) = Call::get(format!("/v1/certificates/{typed}"))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    assert_eq!(checked["data"]["name"], "Ada Lovelace");
    assert_eq!(checked["data"]["signature"]["check"], "valid");
    let (status, _) = Call::get("/v1/certificates/AAAAAAAAAAAA")
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A name changed in the database no longer matches the signature.
    sqlx::query("UPDATE site.certificats SET nom = 'Eve' WHERE code = $1")
        .bind(&code)
        .execute(&env.owner)
        .await
        .unwrap();
    let (_, forged) = Call::get(format!("/v1/certificates/{code}"))
        .send(&env.app)
        .await;
    assert_eq!(forged["data"]["signature"]["check"], "invalid");

    // The admins see who took it, revoke it and give it back.
    let (_, detail) = Call::get(format!("/v1/admin/certifications/{slug}"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(detail["data"]["certificate_count"], 1);
    assert_eq!(detail["data"]["certificates"][0]["code"], code.as_str());
    assert_eq!(detail["data"]["certificates"][0]["pseudo"], ada.pseudo);
    let revocation = format!("/v1/admin/certificates/{code}/revocation");
    let (status, refused) = Call::put(&revocation)
        .member(&admin)
        .json(json!({}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = Call::put(&revocation)
        .member(&admin)
        .json(json!({"reason": "Compte partagé."}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, revoked) = Call::get(format!("/v1/certificates/{code}"))
        .send(&env.app)
        .await;
    assert_eq!(revoked["data"]["status"], "revoked");
    assert_eq!(revoked["data"]["revocation_reason"], "Compte partagé.");
    let (status, _) = Call::delete(&revocation)
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, restored) = Call::get(format!("/v1/certificates/{code}"))
        .send(&env.app)
        .await;
    assert_eq!(restored["data"]["status"], "valid");
    let (status, _) = Call::put("/v1/admin/certificates/AAAAAAAAAAAA/revocation")
        .member(&admin)
        .json(json!({"reason": "Inconnu."}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A certification with certificates is not deleted.
    let (status, kept) = Call::delete(format!("/v1/admin/certifications/{slug}"))
        .member(&admin)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{kept}");
    assert_eq!(kept["reason"], "has_certificates");
    remove(&env, &course, &[&slug]).await;
}

#[tokio::test]
async fn an_admin_gives_a_certificate_to_a_member() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let grace = env.member().verified().create().await;
    let course = course(&env, &admin).await;
    let slug = certification(&env, &admin, &[&course.slug]).await;
    let grant = format!("/v1/admin/certifications/{slug}/certificates");

    // Only an admin, a known member and a name.
    let (status, _) = Call::post(&grant)
        .member(&grace)
        .json(json!({"member": grace.pseudo, "name": "Grace Hopper"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for body in [
        json!({"name": "Grace Hopper"}),
        json!({"member": "personne-de-ce-nom", "name": "Grace Hopper"}),
        json!({"member": grace.pseudo}),
    ] {
        let (status, refused) = Call::post(&grant)
            .member(&admin)
            .json(body)
            .send(&env.app)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    }

    // Grace did nothing of the course: she is given it all the same.
    let (status, given) = Call::post(&grant)
        .member(&admin)
        .json(json!({"member": grace.pseudo.to_uppercase(), "name": "  Grace   Hopper "}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{given}");
    assert_eq!(given["data"]["certificate_count"], 1);
    assert_eq!(given["data"]["certificates"][0]["name"], "Grace Hopper");
    assert_eq!(given["data"]["certificates"][0]["pseudo"], grace.pseudo);
    let code = given["data"]["certificates"][0]["code"]
        .as_str()
        .expect("code")
        .to_owned();

    // It is signed as any other, and it is hers.
    let (_, checked) = Call::get(format!("/v1/certificates/{code}"))
        .send(&env.app)
        .await;
    assert_eq!(checked["data"]["status"], "valid", "{checked}");
    assert_eq!(checked["data"]["signature"]["check"], "valid", "{checked}");
    let (_, mine) = Call::get("/v1/me/certificates")
        .member(&grace)
        .send(&env.app)
        .await;
    assert_eq!(mine["data"][0]["code"], code.as_str());

    // Once per member.
    let (status, twice) = Call::post(&grant)
        .member(&admin)
        .json(json!({"member": grace.pseudo, "name": "Grace Hopper"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{twice}");
    assert_eq!(twice["reason"], "already_certified");
    let (status, _) = Call::post("/v1/admin/certifications/aucune/certificates")
        .member(&admin)
        .json(json!({"member": grace.pseudo, "name": "Grace Hopper"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    sqlx::query("DELETE FROM site.certificats WHERE code = $1")
        .bind(&code)
        .execute(&env.db)
        .await
        .expect("certificate removed");
    remove(&env, &course, &[&slug]).await;
}

#[tokio::test]
async fn certificates_are_for_verified_members_and_admin_routes_for_admins() {
    let Some(env) = Env::new().await else { return };
    let admin = env.member().verified().role("admin").create().await;
    let course = course(&env, &admin).await;
    let slug = certification(&env, &admin, &[&course.slug]).await;
    let take = format!("/v1/certifications/{slug}/certificate");

    let (status, _) = Call::post(&take)
        .json(json!({"name": "Ada Lovelace"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let unverified = env.member().create().await;
    let (status, _) = Call::post(&take)
        .member(&unverified)
        .json(json!({"name": "Ada Lovelace"}))
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = Call::get("/v1/me/certificates").send(&env.app).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let member = env.member().verified().create().await;
    let (status, _) = Call::get("/v1/admin/certifications")
        .member(&member)
        .send(&env.app)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    remove(&env, &course, &[&slug]).await;
}
