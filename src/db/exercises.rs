//! Exercises of published courses, from `contenu` through
//! `published_exercises!()` and the translation sources (`super::sources`,
//! `docs/contract/database.md` §4). They carry no answer: no `solution_md`,
//! no `donnees`, no `correctes`, no `acceptees`, no `sorties`.

use sqlx::PgPool;
use sqlx::types::Json;

macro_rules! exercise_select {
    () => {
        concat!(
            "SELECT e.id, e.type::text AS type, e.title, e.question_md,
                e.position::int AS position,
                -- Translated options when the translation has them (same ids,
                -- same order), else the original ones.
                COALESCE(et.options, e.options) AS options, e.multiple,
                COALESCE(et.pairs, e.pairs) AS pairs, COALESCE(et.code, e.code) AS code,
                ch.position::int AS chapter_position, ch.title AS chapter_title,
                c.slug AS course_slug, c.title AS course_title,
                c.difficulty::text AS course_difficulty,
                et.title AS tr_title, et.question_md AS tr_question_md,
                cht.title AS tr_chapter_title, ct.title AS tr_course_title, ",
            served_lang!("et", "e"),
            " AS lang, ",
            served_lang!("cht", "ch"),
            " AS chapter_lang, ",
            served_lang!("ct", "c"),
            " AS course_lang
           FROM ",
            published_exercises!(),
            " e
           JOIN ",
            published_chapters!(),
            " ch ON ch.id = e.chapter_id
           JOIN ",
            published_courses!(),
            " c ON c.id = e.course_id",
            best_translation!(exercise_translations!(), "exercise_id", "e", "$1"),
            " et ON true",
            best_translation!(chapter_translations!(), "chapter_id", "ch", "$1"),
            " cht ON true",
            best_translation!(course_translations!(), "course_id", "c", "$1"),
            " ct ON true"
        )
    };
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ExerciseRow {
    pub id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub title: String,
    pub question_md: String,
    pub position: i32,
    /// QCM only: `[{"id": "a", "text": "31"}, …]`.
    pub options: Option<Json<serde_json::Value>>,
    pub multiple: Option<bool>,
    /// Pairs only: `{"left": [{"id", "text"}, …], "right": […]}`.
    pub pairs: Option<Json<serde_json::Value>>,
    /// Code only: `{"language": "python", "starter": "…"}`.
    pub code: Option<Json<serde_json::Value>>,
    pub chapter_position: i32,
    pub chapter_title: String,
    pub course_slug: String,
    pub course_title: String,
    pub course_difficulty: String,
    pub tr_title: Option<String>,
    pub tr_question_md: Option<String>,
    pub tr_chapter_title: Option<String>,
    pub tr_course_title: Option<String>,
    pub lang: String,
    pub chapter_lang: String,
    pub course_lang: String,
}

/// Filters of `GET /v1/exercises`.
#[derive(Debug, Default)]
pub struct ExerciseFilters<'a> {
    pub course: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub difficulty: Option<&'a str>,
}

/// One page of exercises, by id, after `after`.
pub async fn list(
    pool: &PgPool,
    tr: Option<&str>,
    filters: &ExerciseFilters<'_>,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<ExerciseRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        exercise_select!(),
        "
          WHERE ($2::text IS NULL OR c.slug = $2)
            AND ($3::text IS NULL OR c.subject_slug = $3)
            AND ($4::text IS NULL OR c.topic_slug = $4)
            AND ($5::text IS NULL OR e.type = $5)
            AND ($6::text IS NULL OR c.difficulty = $6)
            AND ($7::bigint IS NULL OR e.id > $7)
          ORDER BY e.id
          LIMIT $8"
    ))
    .bind(tr)
    .bind(filters.course)
    .bind(filters.subject)
    .bind(filters.topic)
    .bind(filters.kind)
    .bind(filters.difficulty)
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Exercise `id`, if its course is published.
pub async fn find(
    pool: &PgPool,
    tr: Option<&str>,
    id: i64,
) -> Result<Option<ExerciseRow>, sqlx::Error> {
    sqlx::query_as(concat!(exercise_select!(), " WHERE e.id = $2"))
        .bind(tr)
        .bind(id)
        .fetch_optional(pool)
        .await
}
