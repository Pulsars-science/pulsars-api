//! Certifications and certificates (`openapi.yaml`, tag `certifications`;
//! `docs/contract/certifications.md`):
//!
//! - `GET /v1/certifications`: the published certifications;
//! - `GET /v1/certifications/{slug}`: one of them, its courses, and for a
//!   member their progress, whether they may take the certificate, and the
//!   one they took;
//! - `POST /v1/certifications/{slug}/certificate`: takes the certificate,
//!   under the name sent, once every course is completed and enough
//!   exercises are solved;
//! - `GET /v1/me/certificates`: the member's certificates;
//! - `GET /v1/certificates/{code}`: a certificate, for whoever holds its
//!   code, with the result of checking its signature.
//!
//! A certificate is signed with the key the game tokens are signed with
//! (`JWT_SIGNING_KEY_FILE`, published at `/.well-known/jwks.json`). What is
//! signed starts with [`SIGNED_PREFIX`]: it can never be read as a token.

use axum::extract::{OriginalUri, Path, RawQuery, State};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer as _, Verifier as _};
use serde::{Deserialize, Serialize};

use super::courses::timestamp;
use super::public::{served_code, translated};
use super::site::{self, created, not_found, ok};
use crate::auth::member::{MaybeMember, Member, Verified};
use crate::config::{SITE_URL, TokenSigner};
use crate::db::certifications::{
    self, CertificateRow, CertificationRow, CourseRow, NewCertificate,
};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::links;
use crate::state::AppState;

/// First line of what a certificate signs.
pub const SIGNED_PREFIX: &str = "pulsars-certificate-v1";

/// Letters and digits of a certificate code: no `0`, `O`, `1`, `I` or `L`,
/// which are misread on paper.
const CODE_ALPHABET: &[u8; 31] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_CHARS: usize = 12;

const NAME_MIN_CHARS: usize = 2;
const NAME_MAX_CHARS: usize = 80;

#[derive(Debug, Serialize)]
pub struct Certification {
    pub slug: String,
    pub title: String,
    pub description: String,
    /// Share of the graded exercises to solve, in percent.
    pub threshold: i32,
    pub course_count: i64,
    pub lesson_count: i64,
    pub exercise_count: i64,
    pub web_url: String,
}

#[derive(Debug, Serialize)]
pub struct CertificationDetail {
    #[serde(flatten)]
    pub certification: Certification,
    pub courses: Vec<Course>,
    /// `null` for a visitor.
    pub progress: Option<Progress>,
}

#[derive(Debug, Serialize)]
pub struct Course {
    pub slug: String,
    pub title: String,
    pub lang: &'static str,
    pub difficulty: String,
    pub lesson_count: i32,
    pub exercise_count: i32,
    /// The member's: 0 for a visitor.
    pub lessons_done: i32,
    pub completed: bool,
    pub web_url: String,
}

#[derive(Debug, Serialize)]
pub struct Progress {
    pub courses_completed: usize,
    pub courses_total: usize,
    pub exercises_solved: i64,
    /// Exercises the API grades, over every course.
    pub exercises_graded: i64,
    /// How many of them the certificate asks.
    pub exercises_required: i64,
    /// Every course completed and enough exercises solved.
    pub eligible: bool,
    pub certificate: Option<Certificate>,
}

#[derive(Debug, Serialize)]
pub struct Certificate {
    pub code: String,
    pub name: String,
    /// The title signed: the certification's French title when taken.
    pub title: String,
    pub issued_at: String,
    /// `valid` or `revoked`.
    pub status: &'static str,
    pub revoked_at: Option<String>,
    pub revocation_reason: Option<String>,
    pub certification: CertificationRef,
    pub signature: SignatureInfo,
    /// The page that checks this certificate.
    pub verify_url: String,
}

#[derive(Debug, Serialize)]
pub struct CertificationRef {
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct SignatureInfo {
    /// `Ed25519`.
    pub algorithm: &'static str,
    /// The key that signed, as `/.well-known/jwks.json` names it.
    pub kid: String,
    /// The signature, base64url without padding.
    pub value: String,
    /// The exact text signed.
    pub message: String,
    /// `valid`, `invalid`, or `unknown_key` when the API no longer signs
    /// with that key.
    pub check: &'static str,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CertificateBody {
    name: Option<String>,
}

/// The text a certificate signs: one value per line, in this order.
pub fn signed_message(
    code: &str,
    certification_slug: &str,
    name: &str,
    title: &str,
    issued_at: DateTime<Utc>,
) -> String {
    format!(
        "{SIGNED_PREFIX}\n{code}\n{certification_slug}\n{name}\n{title}\n{}",
        timestamp(issued_at)
    )
}

pub fn sign(signer: &TokenSigner, message: &str) -> String {
    URL_SAFE_NO_PAD.encode(signer.key.sign(message.as_bytes()).to_bytes())
}

/// `valid`, `invalid` or `unknown_key`.
pub fn check(
    signer: Option<&TokenSigner>,
    kid: &str,
    message: &str,
    signature: &str,
) -> &'static str {
    let Some(signer) = signer.filter(|s| s.kid == kid) else {
        return "unknown_key";
    };
    let verified = URL_SAFE_NO_PAD
        .decode(signature)
        .ok()
        .and_then(|bytes| Signature::from_slice(&bytes).ok())
        .is_some_and(|signature| {
            signer
                .key
                .verifying_key()
                .verify(message.as_bytes(), &signature)
                .is_ok()
        });
    if verified { "valid" } else { "invalid" }
}

/// One line of a signed text: no line break or other control character,
/// spaces collapsed.
pub fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `https://pulsars.science/certifications/{slug}`.
pub fn certification_url(slug: &str) -> String {
    format!("{SITE_URL}/certifications/{}", links::encode(slug, false))
}

/// `https://pulsars.science/certificats/{code}`.
pub fn certificate_url(code: &str) -> String {
    format!("{SITE_URL}/certificats/{}", links::encode(code, false))
}

pub(crate) fn to_certificate(state: &AppState, row: CertificateRow) -> Certificate {
    let message = signed_message(
        &row.code,
        &row.certification_slug,
        &row.name,
        &row.title,
        row.issued_at,
    );
    let check = check(
        state.config.token_signer.as_ref(),
        &row.kid,
        &message,
        &row.signature,
    );
    Certificate {
        verify_url: certificate_url(&row.code),
        status: if row.revoked_at.is_some() {
            "revoked"
        } else {
            "valid"
        },
        issued_at: timestamp(row.issued_at),
        revoked_at: row.revoked_at.map(timestamp),
        revocation_reason: row.revocation_reason,
        certification: CertificationRef {
            slug: row.certification_slug,
            title: row.certification_title,
        },
        signature: SignatureInfo {
            algorithm: "Ed25519",
            kid: row.kid,
            value: row.signature,
            message,
            check,
        },
        code: row.code,
        name: row.name,
        title: row.title,
    }
}

fn to_certification(row: CertificationRow) -> Certification {
    Certification {
        web_url: certification_url(&row.slug),
        slug: row.slug,
        title: row.title,
        description: row.description,
        threshold: row.threshold,
        course_count: row.course_count,
        lesson_count: row.lesson_count,
        exercise_count: row.exercise_count,
    }
}

/// How many of `graded` exercises a threshold of `threshold` percent asks:
/// rounded up, so that 80 % of 3 is 3.
pub fn required(threshold: i32, graded: i64) -> i64 {
    (i64::from(threshold) * graded + 99) / 100
}

struct Standing {
    courses_completed: usize,
    solved: i64,
    graded: i64,
    required: i64,
    eligible: bool,
}

/// A course is completed when it has lessons and the member did them all; a
/// certification without a published course gives no certificate.
fn standing(threshold: i32, courses: &[CourseRow]) -> Standing {
    let done = |c: &CourseRow| c.lesson_count > 0 && c.lessons_done >= c.lesson_count;
    let courses_completed = courses.iter().filter(|c| done(c)).count();
    let solved: i64 = courses.iter().map(|c| i64::from(c.solved)).sum();
    let graded: i64 = courses.iter().map(|c| i64::from(c.graded)).sum();
    let required = required(threshold, graded);
    Standing {
        eligible: !courses.is_empty() && courses_completed == courses.len() && solved >= required,
        courses_completed,
        solved,
        graded,
        required,
    }
}

fn to_course(row: CourseRow) -> Course {
    Course {
        web_url: links::course(&row.slug),
        completed: row.lesson_count > 0 && row.lessons_done >= row.lesson_count,
        title: translated(row.title, row.tr_title).0,
        lang: served_code(&row.lang),
        slug: row.slug,
        difficulty: row.difficulty,
        lesson_count: row.lesson_count,
        exercise_count: row.exercise_count,
        lessons_done: row.lessons_done,
    }
}

/// `GET /v1/certifications`.
pub async fn list(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let rows = certifications::published(&state.db, lang.code()).await?;
    Ok(ok(rows
        .into_iter()
        .map(to_certification)
        .collect::<Vec<_>>()))
}

async fn published(
    state: &AppState,
    lang: &str,
    slug: &str,
    path: &str,
) -> Result<CertificationRow, ApiError> {
    certifications::find(&state.db, lang, slug)
        .await?
        .ok_or_else(|| {
            not_found(
                format!("No published certification has the slug '{slug}'."),
                path,
            )
        })
}

/// `GET /v1/certifications/{slug}`.
pub async fn show(
    State(state): State<AppState>,
    MaybeMember(member): MaybeMember,
    Path(slug): Path<String>,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let row = published(&state, lang.code(), &slug, uri.path()).await?;
    let user_id = member.as_ref().map(Member::id);
    let courses = certifications::courses(&state.db, lang.code(), user_id, row.id).await?;
    let progress = match user_id {
        None => None,
        Some(user_id) => {
            let standing = standing(row.threshold, &courses);
            let certificate =
                certifications::certificate_of(&state.db, lang.code(), user_id, row.id).await?;
            Some(Progress {
                courses_completed: standing.courses_completed,
                courses_total: courses.len(),
                exercises_solved: standing.solved,
                exercises_graded: standing.graded,
                exercises_required: standing.required,
                eligible: standing.eligible,
                certificate: certificate.map(|c| to_certificate(&state, c)),
            })
        }
    };
    Ok(ok(CertificationDetail {
        certification: to_certification(row),
        courses: courses.into_iter().map(to_course).collect(),
        progress,
    }))
}

fn field(name: &str, code: &'static str, detail: &str) -> ApiError {
    ApiError::InvalidFields(vec![ParameterError::field(name, code, detail)])
}

/// The name printed on a certificate: 2 to 80 characters on one line.
pub(crate) fn holder_name(value: Option<&str>) -> Result<String, ApiError> {
    let name = one_line(value.unwrap_or_default());
    match name.chars().count() {
        0 => Err(field("name", "required", "is required")),
        n if n < NAME_MIN_CHARS => Err(field("name", "too_short", "must be at least 2 characters")),
        n if n > NAME_MAX_CHARS => Err(field("name", "too_long", "must be at most 80 characters")),
        _ => Ok(name),
    }
}

/// Twelve characters of [`CODE_ALPHABET`].
fn new_code() -> Result<String, ApiError> {
    let mut code = String::with_capacity(CODE_CHARS);
    while code.len() < CODE_CHARS {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|e| ApiError::Internal(format!("no randomness for a certificate: {e}")))?;
        // 248 = 8 × 31: no modulo bias.
        for byte in bytes.into_iter().filter(|b| *b < 248) {
            if code.len() < CODE_CHARS {
                code.push(char::from(CODE_ALPHABET[usize::from(byte % 31)]));
            }
        }
    }
    Ok(code)
}

/// Signs and stores the certificate of `user_id` for a certification, in the
/// name given. `false` when that member already has one: nothing is written.
/// 503 `not_configured` without a signing key.
pub(crate) async fn issue(
    state: &AppState,
    certification_id: i64,
    slug: &str,
    title_fr: &str,
    user_id: i64,
    name: &str,
) -> Result<bool, ApiError> {
    let signer = state
        .config
        .token_signer
        .as_ref()
        .ok_or(ApiError::ServiceUnavailable {
            reason: "not_configured",
            detail: "No signing key is configured.".to_owned(),
        })?;
    let code = new_code()?;
    let title = one_line(title_fr);
    let mut tx = state.db.begin().await?;
    let issued_at = certifications::now(&mut tx).await?;
    let message = signed_message(&code, slug, name, &title, issued_at);
    let signature = sign(signer, &message);
    let stored = certifications::insert(
        &mut tx,
        &NewCertificate {
            code: &code,
            certification_id,
            user_id,
            name,
            title: &title,
            issued_at,
            kid: &signer.kid,
            signature: &signature,
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user_id, certification = %slug, "certificate issued");
    Ok(stored)
}

/// `POST /v1/certifications/{slug}/certificate` `{"name": "…"}`: 201 with
/// the certificate; 200 with the one the member already has (its name is
/// not changed); 409 `not_eligible` while something is missing.
pub async fn take(
    State(state): State<AppState>,
    Verified(member): Verified,
    Path(slug): Path<String>,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<CertificateBody>,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let row = published(&state, lang.code(), &slug, uri.path()).await?;
    if let Some(existing) =
        certifications::certificate_of(&state.db, lang.code(), member.id(), row.id).await?
    {
        return Ok(ok(to_certificate(&state, existing)));
    }
    let name = holder_name(body.name.as_deref())?;
    let courses =
        certifications::courses(&state.db, lang.code(), Some(member.id()), row.id).await?;
    if !standing(row.threshold, &courses).eligible {
        return Err(ApiError::Conflict {
            reason: "not_eligible",
            detail: "Every course must be completed and enough exercises solved.".to_owned(),
        });
    }
    issue(&state, row.id, &row.slug, &row.title_fr, member.id(), &name).await?;
    // Read back: two requests at once leave one certificate, the first.
    let stored = certifications::certificate_of(&state.db, lang.code(), member.id(), row.id)
        .await?
        .ok_or_else(|| ApiError::Internal("the certificate was not stored".to_owned()))?;
    Ok(created(to_certificate(&state, stored)))
}

/// `GET /v1/me/certificates`.
pub async fn mine(
    State(state): State<AppState>,
    member: Member,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let rows = certifications::certificates_of(&state.db, lang.code(), member.id()).await?;
    Ok(ok(rows
        .into_iter()
        .map(|row| to_certificate(&state, row))
        .collect::<Vec<_>>()))
}

/// `GET /v1/certificates/{code}`: whoever holds the code may check it.
pub async fn verify(
    State(state): State<AppState>,
    Path(code): Path<String>,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let missing = || not_found(format!("No certificate has the code '{code}'."), uri.path());
    // Codes are printed with dashes and may be typed in lower case.
    let typed: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if typed.len() != CODE_CHARS {
        return Err(missing());
    }
    let row = certifications::certificate(&state.db, lang.code(), &typed)
        .await?
        .ok_or_else(missing)?;
    Ok(ok(to_certificate(&state, row)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::token::testing;

    fn course(lessons: i32, done: i32, graded: i32, solved: i32) -> CourseRow {
        CourseRow {
            slug: "c".into(),
            title: "C".into(),
            tr_title: None,
            lang: "fr".into(),
            difficulty: "debutant".into(),
            lesson_count: lessons,
            exercise_count: graded,
            lessons_done: done,
            graded,
            solved,
        }
    }

    #[test]
    fn the_threshold_rounds_up() {
        assert_eq!(required(80, 3), 3);
        assert_eq!(required(80, 10), 8);
        assert_eq!(required(0, 10), 0);
        assert_eq!(required(100, 7), 7);
        assert_eq!(required(80, 0), 0);
    }

    #[test]
    fn a_certificate_asks_every_course_and_enough_exercises() {
        assert!(standing(80, &[course(3, 3, 10, 8), course(2, 2, 0, 0)]).eligible);
        // One lesson missing.
        assert!(!standing(80, &[course(3, 2, 10, 10)]).eligible);
        // One exercise missing.
        assert!(!standing(80, &[course(3, 3, 10, 7)]).eligible);
        // A course without lessons is never completed; no course, no certificate.
        assert!(!standing(0, &[course(0, 0, 0, 0)]).eligible);
        assert!(!standing(0, &[]).eligible);
    }

    #[test]
    fn a_signature_covers_every_line() {
        let signer = testing::signer();
        let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let message = signed_message("ABCDEFGHJKMN", "quant", "Ada Lovelace", "Trading", at);
        assert_eq!(
            message,
            "pulsars-certificate-v1\nABCDEFGHJKMN\nquant\nAda Lovelace\nTrading\n2027-01-15T08:00:00Z"
        );
        let signature = sign(&signer, &message);
        assert_eq!(
            check(Some(&signer), &signer.kid, &message, &signature),
            "valid"
        );
        let other = message.replace("Ada", "Eve");
        assert_eq!(
            check(Some(&signer), &signer.kid, &other, &signature),
            "invalid"
        );
        assert_eq!(
            check(Some(&signer), &signer.kid, &message, "not base64"),
            "invalid"
        );
        assert_eq!(
            check(Some(&signer), "another-key", &message, &signature),
            "unknown_key"
        );
        assert_eq!(
            check(None, &signer.kid, &message, &signature),
            "unknown_key"
        );
    }

    #[test]
    fn names_hold_on_one_line() {
        assert_eq!(
            holder_name(Some("  Ada \n Lovelace ")).ok().as_deref(),
            Some("Ada Lovelace")
        );
        assert!(holder_name(Some("A")).is_err());
        assert!(holder_name(Some("   ")).is_err());
        assert!(holder_name(None).is_err());
        assert!(holder_name(Some(&"x".repeat(81))).is_err());
    }

    #[test]
    fn codes_are_twelve_unambiguous_characters() {
        let code = new_code().unwrap();
        assert_eq!(code.len(), 12);
        assert!(code.bytes().all(|b| CODE_ALPHABET.contains(&b)));
        assert_ne!(code, new_code().unwrap());
    }
}
