//! Certifications (`contenu.certifications`, `contenu.certification_courses`)
//! and the certificates members took (`site.certificats`):
//! `docs/contract/certifications.md`.
//!
//! A certification counts published courses only: a course taken back from
//! the library no longer asks anything of the member, and counts again once
//! published.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

/// The text of column `$column` (one text per language) in `$lang`, else in
/// English, else in French, as the courses fall back.
macro_rules! text_in {
    ($column:literal, $lang:literal) => {
        concat!(
            "coalesce(nullif(",
            $column,
            " ->> ",
            $lang,
            "::text, ''), nullif(",
            $column,
            " ->> 'en', ''), ",
            $column,
            " ->> 'fr')"
        )
    };
}

/// A published certification, with what it asks.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CertificationRow {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub description: String,
    /// The French title: what a certificate keeps and signs.
    pub title_fr: String,
    pub threshold: i32,
    pub course_count: i64,
    pub lesson_count: i64,
    pub exercise_count: i64,
}

macro_rules! certification_select {
    () => {
        concat!(
            "SELECT c.id, c.slug, ",
            text_in!("c.titre", "$1"),
            " AS title, ",
            text_in!("c.description", "$1"),
            " AS description, c.titre ->> 'fr' AS title_fr, c.seuil::int AS threshold,
                count(pc.id) AS course_count,
                coalesce(sum(pc.lesson_count), 0)::bigint AS lesson_count,
                coalesce(sum(pc.exercise_count), 0)::bigint AS exercise_count
           FROM contenu.certifications c
           LEFT JOIN contenu.certification_courses cc ON cc.certification_id = c.id
           LEFT JOIN ",
            published_courses!(),
            " pc ON pc.id = cc.course_id
          WHERE c.statut = 'publie'"
        )
    };
}

/// The published certifications, oldest first.
pub async fn published(pool: &PgPool, lang: &str) -> Result<Vec<CertificationRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        certification_select!(),
        " GROUP BY c.id ORDER BY c.id"
    ))
    .bind(lang)
    .fetch_all(pool)
    .await
}

/// The published certification `slug`.
pub async fn find(
    pool: &PgPool,
    lang: &str,
    slug: &str,
) -> Result<Option<CertificationRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        certification_select!(),
        " AND c.slug = $2 GROUP BY c.id"
    ))
    .bind(lang)
    .bind(slug)
    .fetch_optional(pool)
    .await
}

/// A published course of a certification, with the member's progress on it
/// (zeros for a visitor).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CourseRow {
    pub slug: String,
    pub title: String,
    pub tr_title: Option<String>,
    pub lang: String,
    pub difficulty: String,
    pub lesson_count: i32,
    pub exercise_count: i32,
    pub lessons_done: i32,
    /// Exercises the API grades: every type but `reponse_libre`.
    pub graded: i32,
    /// Those the member solved.
    pub solved: i32,
}

/// The courses of certification `id`, in order. `$1` lang, `$2` member.
pub async fn courses(
    pool: &PgPool,
    lang: &str,
    user_id: Option<i64>,
    id: i64,
) -> Result<Vec<CourseRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT pc.slug, pc.title, ct.title AS tr_title, ",
        served_lang!("ct", "pc"),
        " AS lang, pc.difficulty::text AS difficulty, pc.lesson_count, pc.exercise_count,
                (SELECT count(*) FROM site.lesson_progress lp
                   JOIN contenu.lessons l ON l.id = lp.lesson_id
                   JOIN contenu.chapters ch ON ch.id = l.chapter_id
                  WHERE lp.user_id = $2 AND ch.course_id = pc.id)::int AS lessons_done,
                (SELECT count(*) FROM contenu.exercises e
                   JOIN contenu.chapters ch ON ch.id = e.chapter_id
                  WHERE ch.course_id = pc.id AND e.type <> 'reponse_libre')::int AS graded,
                (SELECT count(DISTINCT a.exercise_id) FROM site.exercise_attempts a
                   JOIN contenu.exercises e ON e.id = a.exercise_id
                   JOIN contenu.chapters ch ON ch.id = e.chapter_id
                  WHERE a.user_id = $2 AND a.correct AND ch.course_id = pc.id
                    AND e.type <> 'reponse_libre')::int AS solved
           FROM contenu.certification_courses cc
           JOIN ",
        published_courses!(),
        " pc ON pc.id = cc.course_id",
        best_translation!(course_translations!(), "course_id", "pc", "$1"),
        " ct ON true
          WHERE cc.certification_id = $3
          ORDER BY cc.ordre, pc.id"
    ))
    .bind(lang)
    .bind(user_id)
    .bind(id)
    .fetch_all(pool)
    .await
}

/// A certificate, with the slug and title of its certification.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CertificateRow {
    pub code: String,
    pub name: String,
    /// The title signed: the French one, when the certificate was taken.
    pub title: String,
    pub issued_at: DateTime<Utc>,
    pub kid: String,
    pub signature: String,
    pub revoked_at: Option<DateTime<Utc>>,
    pub revocation_reason: Option<String>,
    pub certification_slug: String,
    /// The certification's title today, in the language asked.
    pub certification_title: String,
}

macro_rules! certificate_select {
    () => {
        concat!(
            "SELECT k.code, k.nom AS name, k.titre AS title,
                k.delivre_le AT TIME ZONE 'UTC' AS issued_at, k.kid, k.signature,
                k.revoque_le AT TIME ZONE 'UTC' AS revoked_at,
                k.revoque_motif AS revocation_reason,
                c.slug AS certification_slug, ",
            text_in!("c.titre", "$1"),
            " AS certification_title
           FROM site.certificats k
           JOIN contenu.certifications c ON c.id = k.certification_id"
        )
    };
}

/// The certificate `code`, whoever asks: the code is the secret.
pub async fn certificate(
    pool: &PgPool,
    lang: &str,
    code: &str,
) -> Result<Option<CertificateRow>, sqlx::Error> {
    sqlx::query_as(concat!(certificate_select!(), " WHERE k.code = $2"))
        .bind(lang)
        .bind(code)
        .fetch_optional(pool)
        .await
}

/// The member's certificate of certification `id`.
pub async fn certificate_of(
    pool: &PgPool,
    lang: &str,
    user_id: i64,
    id: i64,
) -> Result<Option<CertificateRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        certificate_select!(),
        " WHERE k.user_id = $2 AND k.certification_id = $3"
    ))
    .bind(lang)
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Every certificate of the member, last taken first.
pub async fn certificates_of(
    pool: &PgPool,
    lang: &str,
    user_id: i64,
) -> Result<Vec<CertificateRow>, sqlx::Error> {
    sqlx::query_as(concat!(
        certificate_select!(),
        " WHERE k.user_id = $2 ORDER BY k.delivre_le DESC, k.id DESC"
    ))
    .bind(lang)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// The second the next certificate is dated: the database's clock, as every
/// other timestamp of the site.
pub async fn now(conn: &mut PgConnection) -> Result<DateTime<Utc>, sqlx::Error> {
    sqlx::query_scalar("SELECT date_trunc('second', now())")
        .fetch_one(conn)
        .await
}

/// What a certificate stores.
#[derive(Debug)]
pub struct NewCertificate<'a> {
    pub code: &'a str,
    pub certification_id: i64,
    pub user_id: i64,
    pub name: &'a str,
    pub title: &'a str,
    pub issued_at: DateTime<Utc>,
    pub kid: &'a str,
    pub signature: &'a str,
}

/// Stores a certificate. `false` when the member already has one of this
/// certification (two requests at once): nothing is written.
pub async fn insert(
    conn: &mut PgConnection,
    new: &NewCertificate<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO site.certificats (code, certification_id, user_id, nom, titre, delivre_le,
                                       kid, signature)
         VALUES ($1, $2, $3, $4, $5, $6 AT TIME ZONE 'UTC', $7, $8)
         ON CONFLICT (certification_id, user_id) DO NOTHING",
    )
    .bind(new.code)
    .bind(new.certification_id)
    .bind(new.user_id)
    .bind(new.name)
    .bind(new.title)
    .bind(new.issued_at)
    .bind(new.kid)
    .bind(new.signature)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
