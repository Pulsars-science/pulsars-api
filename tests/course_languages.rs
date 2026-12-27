//! A course written in another language than French, and the language its
//! texts are served in: the one asked for, else English, else the one it is
//! written in (`best_translation!()` in `src/db/sources.rs`).
//!
//! The course is planted here and removed at the end. Test binaries run one
//! after the other, so the lists the other tests check never see it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use common::{Call, Env};
use serde_json::{Value, json};

const SLUG: &str = "test-english-only-course";

async fn remove(env: &Env) {
    sqlx::query(
        "WITH c AS (SELECT id FROM contenu.courses WHERE slug = $1),
              ch AS (SELECT id FROM contenu.chapters WHERE course_id IN (SELECT id FROM c)),
              l AS (SELECT id FROM contenu.lessons WHERE chapter_id IN (SELECT id FROM ch)),
              e AS (SELECT id FROM contenu.exercises WHERE chapter_id IN (SELECT id FROM ch))
         DELETE FROM contenu.contenu_translations t
          WHERE (t.traduisible_type = 'course' AND t.traduisible_id IN (SELECT id FROM c))
             OR (t.traduisible_type = 'chapter' AND t.traduisible_id IN (SELECT id FROM ch))
             OR (t.traduisible_type = 'lesson' AND t.traduisible_id IN (SELECT id FROM l))
             OR (t.traduisible_type = 'exercise' AND t.traduisible_id IN (SELECT id FROM e))",
    )
    .bind(SLUG)
    .execute(&env.owner)
    .await
    .unwrap();
    for table in ["exercises", "lessons"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM contenu.{table} WHERE chapter_id IN (
                 SELECT ch.id FROM contenu.chapters ch
                   JOIN contenu.courses c ON c.id = ch.course_id WHERE c.slug = $1)"
        )))
        .bind(SLUG)
        .execute(&env.owner)
        .await
        .unwrap();
    }
    sqlx::query(
        "DELETE FROM contenu.chapters WHERE course_id IN
             (SELECT id FROM contenu.courses WHERE slug = $1)",
    )
    .bind(SLUG)
    .execute(&env.owner)
    .await
    .unwrap();
    sqlx::query("DELETE FROM contenu.courses WHERE slug = $1")
        .bind(SLUG)
        .execute(&env.owner)
        .await
        .unwrap();
}

/// An English course with one chapter, one lesson and one exercise;
/// translated into Korean, except its chapter.
async fn plant(env: &Env) -> i64 {
    let course: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.courses (titre, slug, description, theme, difficulte, duree_estimee,
                                      tags, auteur_id, statut, published_at, created_at, updated_at,
                                      langue)
         VALUES ('The cube', $1, 'A course written in English only.', 'Rubik''s Cube – CFOP',
                 'debutant', 30, '[]', 1, 'publie', '2026-08-19 10:00:00', '2026-08-19 10:00:00',
                 '2026-08-19 10:00:00', 'en')
         RETURNING id",
    )
    .bind(SLUG)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    let chapter: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.chapters (course_id, titre, ordre) VALUES ($1, 'Notation', 1)
         RETURNING id",
    )
    .bind(course)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    let lesson: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.lessons (chapter_id, titre, slug, contenu_md, ordre, updated_at)
         VALUES ($1, 'The faces', 'the-faces', 'A cube has six faces.', 1, '2026-08-19 10:00:00')
         RETURNING id",
    )
    .bind(chapter)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    let exercise: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.exercises (chapter_id, type, titre, question_md, donnees, solution_md,
                                        ordre, updated_at)
         VALUES ($1, 'reponse_courte', 'Count the faces', 'How many faces?',
                 '{\"acceptees\":[\"6\"]}', 'Six faces.', 1, '2026-08-19 10:00:00')
         RETURNING id",
    )
    .bind(chapter)
    .fetch_one(&env.owner)
    .await
    .unwrap();
    for (kind, id, champs) in [
        (
            "course",
            course,
            json!({"titre": "큐브", "description": "영어로만 쓰인 강좌."}),
        ),
        (
            "lesson",
            lesson,
            json!({"titre": "면", "contenu_md": "큐브에는 면이 여섯 개 있습니다."}),
        ),
        (
            "exercise",
            exercise,
            json!({"titre": "면 세기", "question_md": "면은 몇 개입니까?", "solution_md": "여섯 개."}),
        ),
    ] {
        sqlx::query(
            "INSERT INTO contenu.contenu_translations
                 (traduisible_type, traduisible_id, langue, champs, source_hash, created_at, updated_at)
             VALUES ($1, $2, 'ko', $3::jsonb::json, 'test', now(), now())",
        )
        .bind(kind)
        .bind(id)
        .bind(champs)
        .execute(&env.owner)
        .await
        .unwrap();
    }
    exercise
}

async fn get(env: &Env, path: &str) -> Value {
    let (status, body) = Call::get(path).send(&env.app).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

#[tokio::test]
async fn a_course_is_served_in_the_language_asked_else_english_else_its_own() {
    let Some(env) = Env::new().await else {
        return;
    };
    remove(&env).await;
    let exercise = plant(&env).await;

    // Written in English, translated into Korean: those two languages.
    for lang in ["en", "fr", "es", "ko"] {
        let body = get(&env, &format!("/v1/courses/{SLUG}?lang={lang}")).await;
        let course = &body["data"];
        assert_eq!(course["available_langs"], json!(["en", "ko"]), "{lang}");
        let (served, title) = if lang == "ko" {
            ("ko", "큐브")
        } else {
            ("en", "The cube")
        };
        assert_eq!(course["lang"], served, "{lang}");
        assert_eq!(course["title"], title, "{lang}");
        // The chapter has no Korean: English, and said so.
        assert_eq!(course["chapters"][0]["lang"], "en", "{lang}");
        assert_eq!(course["chapters"][0]["title"], "Notation", "{lang}");
        assert_eq!(
            course["chapters"][0]["lessons"][0]["lang"], served,
            "{lang}"
        );
        assert_eq!(
            course["chapters"][0]["exercises"][0]["lang"], served,
            "{lang}"
        );

        let body = get(
            &env,
            &format!("/v1/courses/{SLUG}/lessons/the-faces?lang={lang}"),
        )
        .await;
        let lesson = &body["data"];
        assert_eq!(lesson["lang"], served, "{lang}");
        let content = if lang == "ko" {
            "큐브에는 면이 여섯 개 있습니다."
        } else {
            "A cube has six faces."
        };
        assert_eq!(lesson["content_md"], content, "{lang}");
        assert_eq!(lesson["course"]["lang"], served, "{lang}");
        assert_eq!(lesson["chapter"]["lang"], "en", "{lang}");

        let body = get(&env, &format!("/v1/exercises/{exercise}?lang={lang}")).await;
        assert_eq!(body["data"]["lang"], served, "{lang}");
        assert_eq!(body["data"]["course"]["lang"], served, "{lang}");
    }

    // The filter counts the language a course is written in.
    for (lang, listed) in [("en", true), ("ko", true), ("fr", false), ("ru", false)] {
        let body = get(&env, &format!("/v1/courses?available_in={lang}&limit=100")).await;
        let slugs: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["slug"].as_str())
            .collect();
        assert_eq!(slugs.contains(&SLUG), listed, "{lang}: {slugs:?}");
    }

    // A French course asked in a language it does not have: English first.
    let body = get(&env, "/v1/courses/les-bases-du-calcul?lang=ko").await;
    assert_eq!(body["data"]["lang"], "en");
    assert_eq!(body["data"]["title"], "The basics of the calculation");
    // Without any translation: as written.
    let body = get(&env, "/v1/courses/chimie-le-tableau-periodique?lang=ko").await;
    assert_eq!(body["data"]["lang"], "fr");
    assert_eq!(body["data"]["available_langs"], json!(["fr"]));

    remove(&env).await;
}
