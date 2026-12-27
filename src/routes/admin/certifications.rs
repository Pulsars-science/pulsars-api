//! `/v1/admin/certifications` and `/v1/admin/certificates`
//! (`docs/contract/certifications.md`): the admins write the certifications
//! (title and description per language, the courses asked, the share of
//! exercises to solve), publish them, see who took a certificate, and
//! revoke one.

use std::collections::BTreeMap;

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as SqlJson;

use super::{Fields, conflict, created, ok, refused, resolve, unique_slug};
use crate::auth::member::AdminMember;
use crate::db::accounts;
use crate::error::ApiError;
use crate::error::ParameterError;
use crate::extract::Json;
use crate::routes::auth::empty;
use crate::routes::certifications::{
    certificate_url, certification_url, holder_name, issue, one_line,
};
use crate::routes::courses::timestamp;
use crate::routes::params::LANGS;
use crate::state::AppState;

const TABLE: &str = "contenu.certifications";
const TITLE_MIN_CHARS: usize = 5;
const TITLE_MAX_CHARS: usize = 150;
const DESCRIPTION_MIN_CHARS: usize = 20;
const DESCRIPTION_MAX_CHARS: usize = 1000;
const COURSES_MAX: usize = 500;
const REASON_MAX_CHARS: usize = 300;

/// One text per language, `fr` at least.
type Texts = BTreeMap<String, String>;

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: i64,
    slug: String,
    titre: SqlJson<Texts>,
    description: SqlJson<Texts>,
    seuil: i32,
    statut: String,
    courses: i64,
    published_courses: i64,
    certificates: i64,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AdminCertification {
    pub id: i64,
    pub slug: String,
    pub title: Texts,
    pub description: Texts,
    pub threshold: i32,
    /// `brouillon` or `publie`.
    pub status: String,
    pub course_count: i64,
    /// A certification without a published course cannot be published.
    pub publishable: bool,
    pub certificate_count: i64,
    pub updated_at: String,
    pub web_url: String,
}

#[derive(Debug, Serialize)]
struct Detail {
    #[serde(flatten)]
    certification: AdminCertification,
    courses: Vec<Course>,
    certificates: Vec<Certificate>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct Course {
    slug: String,
    title: String,
    /// `brouillon`, `publie` or `archive`: only a published one counts.
    status: String,
    lesson_count: i64,
    exercise_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct CertificateRow {
    code: String,
    name: String,
    pseudo: String,
    issued_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    revocation_reason: Option<String>,
}

#[derive(Debug, Serialize)]
struct Certificate {
    code: String,
    name: String,
    /// The member who took it.
    pseudo: String,
    issued_at: String,
    revoked_at: Option<String>,
    revocation_reason: Option<String>,
    verify_url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CertificationBody {
    title: Option<Texts>,
    description: Option<Texts>,
    threshold: Option<f64>,
    /// Slugs of the courses asked, in order.
    courses: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GrantBody {
    /// The member's pseudo or e-mail address.
    member: Option<String>,
    /// The name printed on the certificate.
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RevocationBody {
    reason: Option<String>,
}

const SELECT: &str = "SELECT c.id, c.slug, c.titre, c.description, c.seuil::int AS seuil, c.statut,
        (SELECT count(*) FROM contenu.certification_courses cc
          WHERE cc.certification_id = c.id) AS courses,
        (SELECT count(*) FROM contenu.certification_courses cc
           JOIN contenu.courses co ON co.id = cc.course_id
          WHERE cc.certification_id = c.id AND co.statut = 'publie'
            AND co.published_at <= (now() AT TIME ZONE 'UTC')) AS published_courses,
        (SELECT count(*) FROM site.certificats k WHERE k.certification_id = c.id) AS certificates,
        c.updated_at AT TIME ZONE 'UTC' AS updated_at
   FROM contenu.certifications c";

fn to_certification(row: Row) -> AdminCertification {
    AdminCertification {
        web_url: certification_url(&row.slug),
        publishable: row.published_courses > 0,
        updated_at: timestamp(row.updated_at),
        id: row.id,
        slug: row.slug,
        title: row.titre.0,
        description: row.description.0,
        threshold: row.seuil,
        status: row.statut,
        course_count: row.courses,
        certificate_count: row.certificates,
    }
}

async fn find(state: &AppState, id: i64) -> Result<AdminCertification, ApiError> {
    Ok(to_certification(
        sqlx::query_as::<_, Row>(sql!("{SELECT} WHERE c.id = $1"))
            .bind(id)
            .fetch_one(&state.db)
            .await?,
    ))
}

async fn detail(state: &AppState, id: i64) -> Result<Detail, ApiError> {
    let certification = find(state, id).await?;
    let courses: Vec<Course> = sqlx::query_as(
        "SELECT co.slug, co.titre AS title, co.statut AS status,
                (SELECT count(*) FROM contenu.lessons l
                   JOIN contenu.chapters ch ON ch.id = l.chapter_id
                  WHERE ch.course_id = co.id) AS lesson_count,
                (SELECT count(*) FROM contenu.exercises e
                   JOIN contenu.chapters ch ON ch.id = e.chapter_id
                  WHERE ch.course_id = co.id) AS exercise_count
           FROM contenu.certification_courses cc
           JOIN contenu.courses co ON co.id = cc.course_id
          WHERE cc.certification_id = $1
          ORDER BY cc.ordre, co.id",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let certificates: Vec<CertificateRow> = sqlx::query_as(
        "SELECT k.code, k.nom AS name, u.pseudo,
                k.delivre_le AT TIME ZONE 'UTC' AS issued_at,
                k.revoque_le AT TIME ZONE 'UTC' AS revoked_at,
                k.revoque_motif AS revocation_reason
           FROM site.certificats k
           JOIN site.users u ON u.id = k.user_id
          WHERE k.certification_id = $1
          ORDER BY k.delivre_le DESC, k.id DESC",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Detail {
        certification,
        courses,
        certificates: certificates
            .into_iter()
            .map(|row| Certificate {
                verify_url: certificate_url(&row.code),
                issued_at: timestamp(row.issued_at),
                revoked_at: row.revoked_at.map(timestamp),
                code: row.code,
                name: row.name,
                pseudo: row.pseudo,
                revocation_reason: row.revocation_reason,
            })
            .collect(),
    })
}

/// The texts of a field: a known language each, trimmed, the blank ones
/// left out, French required and within `min` and `max` characters.
fn texts(
    fields: &mut Fields,
    name: &str,
    value: Option<Texts>,
    min: usize,
    max: usize,
    single_line: bool,
) -> Texts {
    let mut out = Texts::new();
    for (lang, text) in value.unwrap_or_default() {
        let pointer = format!("{name}.{lang}");
        if !LANGS.contains(&lang.as_str()) {
            fields.push(&pointer, "invalid", "is not a language of the site");
            continue;
        }
        let text = if single_line {
            one_line(&text)
        } else {
            text.trim().to_owned()
        };
        if text.is_empty() {
            continue;
        }
        let length = text.chars().count();
        if length < min {
            fields.push(
                &pointer,
                "too_short",
                format!("must be at least {min} characters"),
            );
        } else if length > max {
            fields.push(
                &pointer,
                "too_long",
                format!("must be at most {max} characters"),
            );
        }
        out.insert(lang, text);
    }
    if !out.contains_key("fr") {
        fields.push(&format!("{name}.fr"), "required", "is required");
    }
    out
}

struct Checked {
    title: Texts,
    description: Texts,
    threshold: i16,
    /// Ids of the courses, in order.
    courses: Vec<i64>,
}

/// Checks the body: 422 with every field at fault. A slug sent twice counts
/// once, at its first place.
async fn checked(state: &AppState, body: CertificationBody) -> Result<Checked, ApiError> {
    let mut fields = Fields::default();
    let title = texts(
        &mut fields,
        "title",
        body.title,
        TITLE_MIN_CHARS,
        TITLE_MAX_CHARS,
        true,
    );
    let description = texts(
        &mut fields,
        "description",
        body.description,
        DESCRIPTION_MIN_CHARS,
        DESCRIPTION_MAX_CHARS,
        false,
    );
    let threshold = fields.number("threshold", body.threshold, 0.0, 100.0);
    if threshold.fract() != 0.0 {
        fields.push("threshold", "invalid", "must be a whole number");
    }
    let mut slugs: Vec<String> = Vec::new();
    for slug in body.courses.unwrap_or_default() {
        let slug = slug.trim().to_owned();
        if !slug.is_empty() && !slugs.contains(&slug) {
            slugs.push(slug);
        }
    }
    if slugs.len() > COURSES_MAX {
        fields.push(
            "courses",
            "too_many",
            format!("must hold at most {COURSES_MAX} courses"),
        );
    }
    let known: Vec<(String, i64)> =
        sqlx::query_as("SELECT slug::text, id FROM contenu.courses WHERE slug = ANY($1)")
            .bind(&slugs)
            .fetch_all(&state.db)
            .await?;
    let mut courses = Vec::with_capacity(slugs.len());
    for (index, slug) in slugs.iter().enumerate() {
        match known.iter().find(|(known, _)| known == slug) {
            Some((_, id)) => courses.push(*id),
            None => fields.push(
                &format!("courses[{index}]"),
                "unknown",
                format!("no course has the slug '{slug}'"),
            ),
        }
    }
    fields.finish()?;
    Ok(Checked {
        title,
        description,
        // Checked above: a whole number from 0 to 100.
        threshold: threshold as i16,
        courses,
    })
}

async fn set_courses(
    tx: &mut sqlx::PgConnection,
    id: i64,
    courses: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM contenu.certification_courses WHERE certification_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO contenu.certification_courses (certification_id, course_id, ordre)
         SELECT $1, course_id, n::smallint FROM unnest($2::bigint[]) WITH ORDINALITY AS t(course_id, n)",
    )
    .bind(id)
    .bind(courses)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// `GET /v1/admin/certifications`: every certification, oldest first.
pub async fn list(
    State(state): State<AppState>,
    _admin: AdminMember,
) -> Result<Response, ApiError> {
    let rows: Vec<Row> = sqlx::query_as(sql!("{SELECT} ORDER BY c.id"))
        .fetch_all(&state.db)
        .await?;
    Ok(ok(rows
        .into_iter()
        .map(to_certification)
        .collect::<Vec<_>>()))
}

/// `POST /v1/admin/certifications`: always a draft.
pub async fn create(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Json(body): Json<CertificationBody>,
) -> Result<Response, ApiError> {
    let checked = checked(&state, body).await?;
    let title_fr = checked.title.get("fr").cloned().unwrap_or_default();
    let slug = unique_slug(&state.db, TABLE, &title_fr, Some(60), "certification", None).await?;
    let mut tx = state.db.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO contenu.certifications (slug, titre, description, seuil)
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(&slug)
    .bind(SqlJson(&checked.title))
    .bind(SqlJson(&checked.description))
    .bind(checked.threshold)
    .fetch_one(&mut *tx)
    .await?;
    set_courses(&mut tx, id, &checked.courses).await?;
    tx.commit().await?;
    tracing::info!(admin_id = admin.id(), %slug, "certification created");
    Ok(created(detail(&state, id).await?))
}

/// `GET /v1/admin/certifications/{slug}`: with its courses, whatever their
/// status, and the certificates taken.
pub async fn show(
    State(state): State<AppState>,
    _admin: AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    Ok(ok(detail(&state, id).await?))
}

/// `PUT /v1/admin/certifications/{slug}`: replaces the texts, the threshold
/// and the list of courses. The slug stays: certificates sign it.
pub async fn update(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<CertificationBody>,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    let checked = checked(&state, body).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE contenu.certifications
            SET titre = $2, description = $3, seuil = $4,
                updated_at = date_trunc('second', now() AT TIME ZONE 'UTC')
          WHERE id = $1",
    )
    .bind(id)
    .bind(SqlJson(&checked.title))
    .bind(SqlJson(&checked.description))
    .bind(checked.threshold)
    .execute(&mut *tx)
    .await?;
    set_courses(&mut tx, id, &checked.courses).await?;
    tx.commit().await?;
    tracing::info!(admin_id = admin.id(), %slug, "certification updated");
    Ok(ok(detail(&state, id).await?))
}

/// `DELETE /v1/admin/certifications/{slug}`: 409 `has_certificates` once a
/// member took its certificate.
pub async fn delete(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    let deleted = sqlx::query(
        "DELETE FROM contenu.certifications c
          WHERE c.id = $1
            AND NOT EXISTS (SELECT 1 FROM site.certificats k WHERE k.certification_id = c.id)",
    )
    .bind(id)
    .execute(&state.db)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(conflict(
            "has_certificates",
            "Members took this certificate: it can be unpublished, not deleted.",
        ));
    }
    tracing::info!(admin_id = admin.id(), %slug, "certification deleted");
    Ok(empty())
}

async fn set_status(state: &AppState, id: i64, status: &str) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE contenu.certifications
            SET statut = $2, updated_at = date_trunc('second', now() AT TIME ZONE 'UTC')
          WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .execute(&state.db)
    .await?;
    Ok(())
}

/// `POST /v1/admin/certifications/{slug}/publish`: 422 `no_courses` without
/// a published course.
pub async fn publish(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    if !find(&state, id).await?.publishable {
        return Err(refused(
            "no_courses",
            "A certification needs at least one published course.",
        ));
    }
    set_status(&state, id, "publie").await?;
    tracing::info!(admin_id = admin.id(), %slug, "certification published");
    Ok(ok(find(&state, id).await?))
}

/// `POST /v1/admin/certifications/{slug}/unpublish`: back to a draft. The
/// certificates taken stay valid.
pub async fn unpublish(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    set_status(&state, id, "brouillon").await?;
    tracing::info!(admin_id = admin.id(), %slug, "certification unpublished");
    Ok(ok(find(&state, id).await?))
}

/// `POST /v1/admin/certifications/{slug}/certificates`
/// `{"member": "pseudo or e-mail", "name": "…"}`: an admin gives the
/// certificate to a member, whatever their progress and whether the
/// certification is published or not. 201 with the certification as `show`
/// gives it; 422 on `member` when no account matches; 409
/// `already_certified` when that member has it (revoked or not).
pub async fn grant(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(slug): Path<String>,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<GrantBody>,
) -> Result<Response, ApiError> {
    let id = resolve(&state.db, TABLE, "certification", &slug, uri.path()).await?;
    let certification = find(&state, id).await?;
    let unknown = |code: &'static str, detail: &str| {
        ApiError::InvalidFields(vec![ParameterError::field("member", code, detail)])
    };
    let login = body.member.as_deref().unwrap_or_default().trim();
    if login.is_empty() {
        return Err(unknown("required", "is required"));
    }
    let Some(account) = accounts::find_by_login(&state.db, login).await? else {
        return Err(unknown("unknown", "no member has this pseudo or e-mail"));
    };
    let name = holder_name(body.name.as_deref())?;
    let title_fr = certification.title.get("fr").cloned().unwrap_or_default();
    if !issue(
        &state,
        id,
        &certification.slug,
        &title_fr,
        account.id,
        &name,
    )
    .await?
    {
        return Err(conflict(
            "already_certified",
            "This member already has this certificate.",
        ));
    }
    tracing::info!(
        admin_id = admin.id(),
        user_id = account.id,
        %slug,
        "certificate granted by an admin"
    );
    Ok(created(detail(&state, id).await?))
}

fn no_certificate(code: &str, path: &str) -> ApiError {
    ApiError::NotFound {
        detail: format!("No certificate has the code '{code}'."),
        instance: Some(path.to_owned()),
    }
}

/// `PUT /v1/admin/certificates/{code}/revocation` `{"reason": "…"}`: the
/// certificate is shown as revoked from now on, with the reason.
pub async fn revoke(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(code): Path<String>,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<RevocationBody>,
) -> Result<Response, ApiError> {
    let mut fields = Fields::default();
    let reason = fields.text("reason", body.reason.as_deref(), 3, REASON_MAX_CHARS);
    fields.finish()?;
    let done = sqlx::query(
        "UPDATE site.certificats
            SET revoque_le = coalesce(revoque_le, date_trunc('second', now() AT TIME ZONE 'UTC')),
                revoque_motif = $2
          WHERE code = $1",
    )
    .bind(&code)
    .bind(&reason)
    .execute(&state.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(no_certificate(&code, uri.path()));
    }
    tracing::info!(admin_id = admin.id(), %code, "certificate revoked");
    Ok(empty())
}

/// `DELETE /v1/admin/certificates/{code}/revocation`: valid again.
pub async fn restore(
    State(state): State<AppState>,
    AdminMember(admin): AdminMember,
    Path(code): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let done = sqlx::query(
        "UPDATE site.certificats SET revoque_le = NULL, revoque_motif = NULL WHERE code = $1",
    )
    .bind(&code)
    .execute(&state.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(no_certificate(&code, uri.path()));
    }
    tracing::info!(admin_id = admin.id(), %code, "certificate restored");
    Ok(empty())
}
