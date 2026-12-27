//! Exercises as members do them (`openapi.yaml`, tag `practice`), as
//! Laravel's `ExerciseController` and `CorrecteurExercice`:
//!
//! - `GET /v1/exercises/catalog`: the catalogue of `/exercices`, with each
//!   exercise's state for the member (`solved`) and the `state` filter;
//! - `GET /v1/exercises/random`: one exercise drawn among the same filters
//!   (`/exercices/aleatoire`);
//! - `GET /v1/exercises/facets`: the subjects of the catalogue;
//! - `GET /v1/me/exercises/{id}`: the member's attempts, and the solution
//!   once they tried;
//! - `POST /v1/exercises/{id}/attempts`: an answer, graded here. The
//!   expected answers never leave the API; the solution comes with the
//!   result. A program (`code`) runs in the learner's browser: the API
//!   grades the output the site sends with it, which is as trustworthy as
//!   the learner, like every answer here once the solution is shown.
//!
//! The statement itself is `GET /v1/exercises/{id}`, public and cached.

use std::collections::BTreeMap;

use axum::extract::{OriginalUri, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use serde_json::{Value, json};

use super::courses::timestamp;
use super::exercises::{Exercise, parse_id, to_exercise};
use super::params::{DIFFICULTIES, EXERCISE_TYPES, Lang, MAX_PAGE, Params};
use super::public::{Page, served_code, translated};
use super::site::{self, Rewards, not_found, ok, rewarded};
use crate::auth::member::{MaybeMember, Member, Verified};
use crate::db::exercises;
use crate::db::practice::{self, AnswerKeyRow, CardRow, CatalogFilters};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::links;
use crate::state::AppState;

/// XP of an exercise solved, once per exercise
/// (`Experience::BAREME['exercice']`).
pub const EXERCISE_XP: i32 = 8;

/// Exercises per page of the catalogue, as Laravel's.
const PER_PAGE: u32 = 24;

const STATES: &[&str] = &["todo", "new", "solved"];

/// Longest program, and longest output, of a `code` attempt.
const CODE_MAX_CHARS: usize = 20_000;

/// Most pairs an attempt may hold.
const PAIRS_MAX: usize = 50;

// --- Grading (`CorrecteurExercice`) ------------------------------------------

/// PHP's `strval` on a JSON value of the answer key.
fn strval(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(true) => "1".to_owned(),
        _ => String::new(),
    }
}

/// PHP's `(array)` then `strval` on each item: a list as is, a scalar as a
/// list of one, nothing as none.
fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(strval).collect(),
        Some(Value::Object(map)) => map.values().map(strval).collect(),
        Some(other) => vec![strval(other)],
    }
}

/// A QCM is right when the chosen ids are exactly the right ones, in any
/// order, duplicates ignored.
pub fn grade_qcm(correct: &[String], chosen: &[String]) -> bool {
    let mut correct = correct.to_vec();
    correct.sort();
    let mut chosen = chosen.to_vec();
    chosen.sort();
    chosen.dedup();
    correct == chosen
}

/// A short answer is right when, normalized, it is one of the accepted
/// ones, normalized the same way. An empty answer never is.
pub fn grade_short(accepted: &[String], answer: &str) -> bool {
    let answer = normalize(answer);
    !answer.is_empty() && accepted.iter().any(|a| normalize(a) == answer)
}

/// Pairs are right when every left id of the key got its right id, and
/// nothing else was sent.
pub fn grade_pairs(correct: Option<&Value>, chosen: &BTreeMap<String, String>) -> bool {
    let Some(Value::Object(correct)) = correct else {
        return false;
    };
    !correct.is_empty()
        && correct.len() == chosen.len()
        && correct
            .iter()
            .all(|(left, right)| chosen.get(left).is_some_and(|c| *c == strval(right)))
}

/// What a program printed, as compared: line ends, spaces at the end of a
/// line and empty lines at both ends do not count.
pub fn normalize_output(output: &str) -> String {
    let lines: Vec<&str> = output.lines().map(str::trim_end).collect();
    let first = lines
        .iter()
        .position(|l| !l.is_empty())
        .unwrap_or(lines.len());
    let last = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(first, |i| i + 1);
    lines[first..last].join("\n")
}

/// A program is right when what it printed is one of the accepted outputs.
/// One that printed nothing never is.
pub fn grade_output(accepted: &[String], output: &str) -> bool {
    let output = normalize_output(output);
    !output.is_empty() && accepted.iter().any(|a| normalize_output(a) == output)
}

/// Cyrillic (lower case) to Latin, for the comparison only.
fn cyrillic(c: char) -> Option<&'static str> {
    Some(match c {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' | 'ё' => "e",
        'ж' => "zh",
        'з' => "z",
        'и' => "i",
        'й' => "j",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "c",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "shch",
        'ъ' | 'ь' => "",
        'ы' => "y",
        'э' => "e",
        'ю' => "yu",
        'я' => "ya",
        _ => return None,
    })
}

/// What `iconv('UTF-8', 'ASCII//TRANSLIT//IGNORE')` makes of the
/// characters an answer may hold; any other non-ASCII character is dropped.
fn ascii(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ţ' | 'ť' | 'ŧ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        'þ' => "th",
        'ð' => "d",
        '×' => "x",
        '−' | '‐' | '‑' | '‒' | '–' | '—' => "-",
        '‘' | '’' | '‚' | '′' => "'",
        '²' => "^2",
        '³' => "^3",
        '¹' => "^1",
        '½' => " 1/2",
        '¼' => " 1/4",
        '¾' => " 3/4",
        '\u{a0}' | '\u{202f}' => " ",
        _ => return None,
    })
}

/// The tolerant comparison form of an answer: case, accents, Cyrillic,
/// spaces and final punctuation do not count; `3,5` is `3.5`; mathematical
/// signs stay (`3/4` is not `34`).
pub fn normalize(value: &str) -> String {
    let lower = value.trim().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        if c.is_ascii() {
            out.push(c);
        } else if let Some(latin) = cyrillic(c).or_else(|| ascii(c)) {
            out.push_str(latin);
        }
    }
    let kept: String = out
        .replace(',', ".")
        .chars()
        .filter(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || matches!(
                    c,
                    '-' | '\'' | '.' | '/' | '+' | '*' | '=' | '^' | '(' | ')' | '%'
                )
        })
        .collect();
    kept.trim_matches(|c| ".!?;:,".contains(c)).to_owned()
}

// --- The member's attempts -----------------------------------------------------

#[derive(Debug, Serialize)]
pub struct LastAttempt {
    pub answer: Value,
    pub correct: Option<bool>,
    pub at: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ExerciseState {
    pub attempt_count: i64,
    pub solved: bool,
    pub last_attempt: Option<LastAttempt>,
    /// `null` until the member tried: the solution would otherwise be read
    /// before answering.
    pub solution_md: Option<String>,
    pub lang: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AttemptResult {
    /// `null` for a free answer, never graded: the learner compares it with
    /// the solution.
    pub correct: Option<bool>,
    pub attempt_count: i64,
    pub solution_md: Option<String>,
    pub lang: &'static str,
}

/// The stored answer (Laravel's keys) as the API shows it.
fn shown_answer(stored: Value) -> Value {
    if let Some(text) = stored.get("texte") {
        json!({"text": text})
    } else if let Some(pairs) = stored.get("paires") {
        json!({"pairs": pairs})
    } else if let Some(code) = stored.get("code") {
        json!({"code": code, "output": stored.get("sortie").cloned().unwrap_or(json!(""))})
    } else {
        json!({"options": stored.get("options").cloned().unwrap_or(json!([]))})
    }
}

fn solution(key: &AnswerKeyRow) -> (Option<String>, &'static str) {
    match (&key.tr_solution_md, &key.solution_md) {
        (Some(tr), _) => (
            Some(tr.clone()),
            served_code(key.tr_solution_lang.as_deref().unwrap_or(&key.source_lang)),
        ),
        (None, original) => (original.clone(), served_code(&key.source_lang)),
    }
}

async fn answer_key(
    state: &AppState,
    id: &str,
    lang: Lang,
    path: &str,
) -> Result<AnswerKeyRow, ApiError> {
    let missing = || not_found(format!("No published exercise has the id '{id}'."), path);
    let id = parse_id(id).ok_or_else(missing)?;
    practice::answer_key(&state.db, id, Some(lang.code()))
        .await?
        .ok_or_else(missing)
}

/// `GET /v1/me/exercises/{id}`.
pub async fn mine(
    State(state): State<AppState>,
    member: Member,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let key = answer_key(&state, &id, lang, uri.path()).await?;
    let attempts = practice::attempts(&state.db, member.id(), key.id).await?;
    let (solution_md, served_lang) = solution(&key);
    let tried = attempts.count > 0;
    Ok(ok(ExerciseState {
        attempt_count: attempts.count,
        solved: attempts.solved,
        last_attempt: tried.then(|| LastAttempt {
            answer: shown_answer(attempts.last_answer.map(|a| a.0).unwrap_or(Value::Null)),
            correct: attempts.last_correct,
            at: attempts.last_at.map(timestamp),
        }),
        solution_md: if tried { solution_md } else { None },
        lang: served_lang,
    }))
}

/// `POST /v1/exercises/{id}/attempts`: `{"options": [...]}` for a QCM,
/// `{"pairs": {"<left id>": "<right id>"}}` for pairs, `{"code": "...",
/// "output": "..."}` for a program (what it printed when the site ran it),
/// `{"text": "..."}` otherwise.
pub async fn attempt(
    State(state): State<AppState>,
    Verified(member): Verified,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<serde_json::Map<String, Value>>,
) -> Result<Response, ApiError> {
    let lang = site::lang(query.as_deref())?;
    let key = answer_key(&state, &id, lang, uri.path()).await?;
    let (stored, correct) = match key.kind.as_str() {
        "qcm" => {
            let options = options(body.get("options"))?;
            let right = grade_qcm(&strings(key.correct.as_ref().map(|j| &j.0)), &options);
            (json!({"options": options}), Some(right))
        }
        "paires" => {
            let pairs = pairs(body.get("pairs"))?;
            let right = grade_pairs(key.correct.as_ref().map(|j| &j.0), &pairs);
            (json!({"paires": pairs}), Some(right))
        }
        "code" => {
            let code = text_field("code", body.get("code"), CODE_MAX_CHARS, true)?;
            let output = text_field("output", body.get("output"), CODE_MAX_CHARS, false)?;
            let right = grade_output(&strings(key.outputs.as_ref().map(|j| &j.0)), &output);
            (json!({"code": code, "sortie": output}), Some(right))
        }
        kind => {
            let max = if kind == "reponse_courte" { 500 } else { 5000 };
            let text = text(body.get("text"), max)?;
            let correct = (kind == "reponse_courte").then(|| {
                let mut accepted = strings(key.accepted.as_ref().map(|j| &j.0));
                for tr in &key.tr_accepted {
                    accepted.extend(strings(Some(&tr.0)));
                }
                grade_short(&accepted, &text)
            });
            (json!({"texte": text}), correct)
        }
    };
    let solved_before = practice::record(
        &state.db,
        member.id(),
        key.id,
        key.course_id,
        &stored,
        correct,
    )
    .await?;
    let attempts = practice::attempts(&state.db, member.id(), key.id).await?;
    let (solution_md, served_lang) = solution(&key);
    let xp = if correct == Some(true) && !solved_before {
        EXERCISE_XP
    } else {
        0
    };
    Ok(rewarded(
        StatusCode::CREATED,
        AttemptResult {
            correct,
            attempt_count: attempts.count,
            solution_md,
            lang: served_lang,
        },
        Rewards::new(xp, 0),
    ))
}

fn field(name: &str, code: &'static str, detail: &str) -> ApiError {
    ApiError::InvalidFields(vec![ParameterError::field(name, code, detail)])
}

/// `options`: at least one, each a string of at most 50 characters
/// (trimmed, as Laravel's `TrimStrings`).
fn options(value: Option<&Value>) -> Result<Vec<String>, ApiError> {
    let items = match value {
        None | Some(Value::Null) => return Err(field("options", "required", "is required")),
        Some(Value::Array(items)) if items.is_empty() => {
            return Err(field("options", "required", "is required"));
        }
        Some(Value::Array(items)) => items,
        Some(_) => return Err(field("options", "invalid", "must be an array")),
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let pointer = format!("options/{i}");
            match item {
                Value::String(s) if s.trim().is_empty() => {
                    Err(field(&pointer, "required", "is required"))
                }
                Value::String(s) if s.trim().chars().count() > 50 => {
                    Err(field(&pointer, "too_long", "must be at most 50 characters"))
                }
                Value::String(s) => Ok(s.trim().to_owned()),
                _ => Err(field(&pointer, "invalid", "must be a string")),
            }
        })
        .collect()
}

/// `pairs`: an object of at most [`PAIRS_MAX`] entries, the right id chosen
/// for each left id, each at most 50 characters.
fn pairs(value: Option<&Value>) -> Result<BTreeMap<String, String>, ApiError> {
    let map = match value {
        None | Some(Value::Null) => return Err(field("pairs", "required", "is required")),
        Some(Value::Object(map)) if map.is_empty() => {
            return Err(field("pairs", "required", "is required"));
        }
        Some(Value::Object(map)) if map.len() > PAIRS_MAX => {
            return Err(field("pairs", "too_many", "holds too many pairs"));
        }
        Some(Value::Object(map)) => map,
        Some(_) => return Err(field("pairs", "invalid", "must be an object")),
    };
    map.iter()
        .map(|(left, right)| {
            let pointer = format!("pairs/{left}");
            if left.trim().is_empty() || left.chars().count() > 50 {
                return Err(field("pairs", "invalid", "has an invalid key"));
            }
            match right {
                Value::String(s) if s.trim().is_empty() => {
                    Err(field(&pointer, "required", "is required"))
                }
                Value::String(s) if s.trim().chars().count() > 50 => {
                    Err(field(&pointer, "too_long", "must be at most 50 characters"))
                }
                Value::String(s) => Ok((left.trim().to_owned(), s.trim().to_owned())),
                _ => Err(field(&pointer, "invalid", "must be a string")),
            }
        })
        .collect()
}

/// A string field of at most `max` characters, as sent (a program's
/// indentation and an output's line breaks count); `required` refuses a
/// blank one.
fn text_field(
    name: &str,
    value: Option<&Value>,
    max: usize,
    required: bool,
) -> Result<String, ApiError> {
    match value {
        Some(Value::String(s)) if s.chars().count() > max => Err(field(
            name,
            "too_long",
            &format!("must be at most {max} characters"),
        )),
        Some(Value::String(s)) if required && s.trim().is_empty() => {
            Err(field(name, "required", "is required"))
        }
        Some(Value::String(s)) => Ok(s.clone()),
        None | Some(Value::Null) if !required => Ok(String::new()),
        None | Some(Value::Null) => Err(field(name, "required", "is required")),
        Some(_) => Err(field(name, "invalid", "must be a string")),
    }
}

/// `text`: required, at most `max` characters once trimmed.
fn text(value: Option<&Value>, max: usize) -> Result<String, ApiError> {
    match value {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let s = s.trim();
            if s.chars().count() > max {
                Err(field(
                    "text",
                    "too_long",
                    &format!("must be at most {max} characters"),
                ))
            } else {
                Ok(s.to_owned())
            }
        }
        None | Some(Value::Null) | Some(Value::String(_)) => {
            Err(field("text", "required", "is required"))
        }
        Some(_) => Err(field("text", "invalid", "must be a string")),
    }
}

// --- Catalogue -----------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Card {
    pub id: i64,
    pub title: String,
    pub lang: &'static str,
    #[serde(rename = "type")]
    pub kind: String,
    pub auto_corrected: bool,
    pub course: CourseRef,
    /// Not translated: a filing label.
    pub theme: String,
    pub difficulty: String,
    /// What it earns while not solved yet.
    pub xp: i32,
    /// `null`: never tried (or a visitor); else whether one attempt was right.
    pub solved: Option<bool>,
    pub web_url: String,
}

#[derive(Debug, Serialize)]
pub struct CourseRef {
    pub slug: String,
    pub title: String,
    pub lang: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Subject {
    pub slug: String,
    pub name: String,
    pub exercise_count: i64,
}

#[derive(Debug, Serialize)]
pub struct Facets {
    pub subjects: Vec<Subject>,
}

struct Query {
    lang: Lang,
    search: Option<String>,
    subject: Option<String>,
    kind: Option<&'static str>,
    difficulty: Option<&'static str>,
    state: Option<&'static str>,
    page: u32,
}

impl Query {
    fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        let mut params = Params::parse(raw);
        let lang = params.lang();
        let search = params.text("q", 100);
        let subject = params.text("subject", 255);
        let kind = params.one_of("type", EXERCISE_TYPES);
        let difficulty = params.one_of("difficulty", DIFFICULTIES);
        let state = params.one_of("state", STATES);
        let page = params.integer("page", 1, MAX_PAGE, 1);
        params.finish()?;
        Ok(Self {
            lang,
            search,
            subject,
            kind,
            difficulty,
            state,
            page,
        })
    }

    /// The state filter means nothing without knowing who looks: ignored
    /// for a visitor, as in Laravel.
    fn filters(&self, member: bool) -> CatalogFilters<'_> {
        CatalogFilters {
            search: self.search.as_deref(),
            subject: self.subject.as_deref(),
            kind: self.kind,
            difficulty: self.difficulty,
            state: if member { self.state } else { None },
        }
    }
}

fn card(row: CardRow) -> Card {
    let title = translated(row.title, row.tr_title).0;
    let course_title = translated(row.course_title, row.tr_course_title).0;
    Card {
        id: row.id,
        lang: served_code(&row.lang),
        title,
        auto_corrected: row.kind != "reponse_libre",
        kind: row.kind,
        web_url: links::exercise(&row.course_slug, row.id),
        course: CourseRef {
            slug: row.course_slug,
            title: course_title,
            lang: served_code(&row.course_lang),
        },
        theme: row.theme,
        difficulty: row.difficulty,
        xp: EXERCISE_XP,
        solved: row.solved,
    }
}

/// `GET /v1/exercises/catalog`: `{data, next_cursor: null, total}`.
pub async fn catalog(
    State(state): State<AppState>,
    MaybeMember(member): MaybeMember,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let query = Query::parse(query.as_deref())?;
    let user_id = member.as_ref().map(Member::id);
    let limit = i64::from(PER_PAGE);
    let (rows, total) = practice::catalog(
        &state.db,
        Some(query.lang.code()),
        user_id,
        &query.filters(user_id.is_some()),
        limit,
        i64::from(query.page - 1) * limit,
    )
    .await?;
    Ok(super::auth::no_store(
        StatusCode::OK,
        &Page {
            data: rows.into_iter().map(card).collect::<Vec<_>>(),
            next_cursor: None,
            total: Some(total),
        },
    ))
}

/// `GET /v1/exercises/random`: the exercise, as `GET /v1/exercises/{id}`.
pub async fn random(
    State(state): State<AppState>,
    MaybeMember(member): MaybeMember,
    RawQuery(query): RawQuery,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let query = Query::parse(query.as_deref())?;
    let user_id = member.as_ref().map(Member::id);
    let picked = practice::random(&state.db, user_id, &query.filters(user_id.is_some()))
        .await?
        .ok_or_else(|| not_found("No exercise matches these filters.", uri.path()))?;
    let row = exercises::find(&state.db, Some(query.lang.code()), picked.0)
        .await?
        .ok_or_else(|| not_found("No exercise matches these filters.", uri.path()))?;
    let exercise: Exercise = to_exercise(row);
    Ok(ok(exercise))
}

/// `GET /v1/exercises/facets`.
pub async fn facets(State(state): State<AppState>) -> Result<Response, ApiError> {
    let subjects = practice::subjects(&state.db).await?;
    Ok(ok(Facets {
        subjects: subjects
            .into_iter()
            .map(|(slug, name, exercise_count)| Subject {
                slug,
                name,
                exercise_count,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|&i| i.to_owned()).collect()
    }

    #[test]
    fn a_qcm_needs_all_the_right_options_and_only_them() {
        let correct = s(&["a", "c"]);
        assert!(grade_qcm(&correct, &s(&["a", "c"])));
        assert!(grade_qcm(&correct, &s(&["c", "a"])));
        assert!(grade_qcm(&correct, &s(&["c", "a", "a"])));
        assert!(!grade_qcm(&correct, &s(&["a"])));
        assert!(!grade_qcm(&correct, &s(&["a", "b", "c"])));
        assert_eq!(strings(Some(&json!([1, "b"]))), s(&["1", "b"]));
        assert_eq!(strings(Some(&json!("a"))), s(&["a"]));
        assert!(strings(None).is_empty());
    }

    #[test]
    fn short_answers_ignore_case_accents_and_spaces() {
        let accepted = s(&["main", "<main>"]);
        for answer in ["main", "MAIN", " Main ", "main."] {
            assert!(grade_short(&accepted, answer), "{answer}");
        }
        assert!(!grade_short(&accepted, "body"));
        assert!(!grade_short(&accepted, ""));
        assert!(grade_short(&s(&["élève"]), "ELEVE"));
        assert!(grade_short(&s(&["3,5"]), "3.5"));
        assert!(grade_short(&s(&["3a+3"]), "3a + 3"));
        assert!(!grade_short(&s(&["3/4"]), "34"));
        assert!(grade_short(&s(&["52 euros"]), "52euros!"));
    }

    #[test]
    fn pairs_need_every_left_id_with_its_right_id() {
        let key = json!({"g1": "d2", "g2": "d1"});
        let chosen = |items: &[(&str, &str)]| {
            items
                .iter()
                .map(|&(l, r)| (l.to_owned(), r.to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        assert!(grade_pairs(
            Some(&key),
            &chosen(&[("g1", "d2"), ("g2", "d1")])
        ));
        assert!(!grade_pairs(
            Some(&key),
            &chosen(&[("g1", "d1"), ("g2", "d2")])
        ));
        assert!(!grade_pairs(Some(&key), &chosen(&[("g1", "d2")])));
        assert!(!grade_pairs(
            Some(&key),
            &chosen(&[("g1", "d2"), ("g2", "d1"), ("g3", "d3")])
        ));
        assert!(!grade_pairs(None, &chosen(&[("g1", "d2")])));
        assert!(!grade_pairs(Some(&json!({})), &chosen(&[])));
    }

    #[test]
    fn outputs_ignore_line_ends_and_trailing_spaces() {
        let accepted = s(&["0.5\n1.25"]);
        for output in ["0.5\n1.25", "0.5\n1.25\n", "\n0.5  \r\n1.25\n\n"] {
            assert!(grade_output(&accepted, output), "{output:?}");
        }
        assert!(!grade_output(&accepted, "0.5 1.25"));
        assert!(!grade_output(&accepted, " 0.5\n1.25"));
        assert!(!grade_output(&accepted, ""));
        assert!(!grade_output(&s(&[""]), ""));
        assert_eq!(normalize_output("\n\n"), "");
    }

    #[test]
    fn russian_answers_compare_in_latin_letters() {
        assert_eq!(normalize("Ёлка"), "elka");
        assert!(grade_short(&s(&["сумма"]), "Сумма"));
        assert!(!grade_short(&s(&["сумма"]), "разность"));
    }
}
