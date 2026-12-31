//! The rules of `docs/architecture.md`, checked on the sources and on the
//! running router.
//!
//! The first tests read the repository: which module depends on which, what
//! the router serves against what `openapi.yaml` promises. They need no
//! service. The last ones call every administration route, and need the
//! database like the other integration tests.
//!
//! Where a rule has known exceptions they are listed here, and the list must
//! stay exact: a new exception fails, and so does one that was fixed and not
//! removed from the list.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use common::{Call, Env};
use serde_json::json;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every `.rs` file under `dir`, as a path from the root of the repository.
fn sources(dir: &str) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let relative = path.strip_prefix(root).unwrap();
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let root = root();
    let mut found = Vec::new();
    walk(&root.join(dir), &root, &mut found);
    found.sort();
    found
}

/// The file without its comment lines: a rule is about the code, and the
/// documentation may name any module.
fn code(file: &str) -> String {
    fs::read_to_string(root().join(file))
        .unwrap()
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The files of `dir` whose code contains one of `needles`.
fn using(dir: &str, needles: &[&str]) -> Vec<String> {
    sources(dir)
        .into_iter()
        .filter(|file| {
            let code = code(file);
            needles.iter().any(|needle| code.contains(needle))
        })
        .collect()
}

fn none() -> Vec<String> {
    Vec::new()
}

// --- Layers -----------------------------------------------------------------

/// The rules of the games (`src/flash`) are plain computation: the same
/// answer for the same seed, on a server or in a test. No database, no
/// network, no clock of the runtime, no other module of the API.
#[test]
fn the_rules_of_the_games_depend_on_nothing_else() {
    let outside = [
        "sqlx::",
        "axum::",
        "tokio::",
        "reqwest::",
        "fred::",
        "std::fs",
        "std::net",
    ];
    assert_eq!(using("src/flash", &outside), none());

    let other_modules: Vec<String> = sources("src/flash")
        .into_iter()
        .filter(|file| {
            code(file)
                .split("crate::")
                .skip(1)
                .any(|rest| !rest.starts_with("flash"))
        })
        .collect();
    assert_eq!(other_modules, none());
}

/// `src/db` reads and writes rows. It answers no request: nothing of axum,
/// of the routes or of what surrounds them.
#[test]
fn the_database_layer_knows_nothing_of_http() {
    let http = [
        "axum::",
        "crate::routes",
        "crate::middleware",
        "crate::extract",
        "crate::state",
        "crate::rate_limit",
    ];
    assert_eq!(using("src/db", &http), none());
}

/// The routes are the top of the service: they use the other modules, and
/// are used by none.
#[test]
fn nothing_below_the_routes_depends_on_them() {
    // The session: `Caller`, `live_session` and `session_token` live with the
    // `/v1/auth` routes. The middleware reads the body limits of two routes.
    let known = ["src/auth/member.rs", "src/journal.rs", "src/middleware.rs"];
    let found: Vec<String> = using("src", &["crate::routes"])
        .into_iter()
        .filter(|file| !file.starts_with("src/routes/"))
        .collect();
    assert_eq!(found, known);
}

/// The clients of other services (Stripe, DeepL, Umami, the mail, Podman)
/// and the small tools know neither the database nor the routes.
#[test]
fn the_clients_of_other_services_know_neither_the_database_nor_the_routes() {
    let above = ["crate::routes", "crate::db", "crate::state", "sqlx::"];
    for module in [
        "src/stripe.rs",
        "src/deepl.rs",
        "src/umami.rs",
        "src/podman.rs",
        "src/http_client.rs",
        "src/links.rs",
        "src/crypto.rs",
        "src/time.rs",
    ] {
        let code = code(module);
        let used: Vec<&&str> = above.iter().filter(|n| code.contains(**n)).collect();
        assert!(used.is_empty(), "{module} uses {used:?}");
    }
    assert_eq!(using("src/mail", &above), none());
}

// --- The rules of docs/architecture.md --------------------------------------

/// "JSON logs everywhere": the service writes through `tracing`. Only the
/// commands a person runs in a terminal print.
#[test]
fn the_service_logs_through_tracing_only() {
    let printing: Vec<String> = using("src", &["println!", "eprintln!", "dbg!", "print!"])
        .into_iter()
        .filter(|file| file != "src/cli.rs" && file != "src/main.rs")
        .collect();
    assert_eq!(printing, none());
}

/// `pulsars_api` "reads and writes rows and changes no structure": the
/// structure belongs to the migrations.
#[test]
fn the_service_changes_no_structure() {
    let structure = [
        "CREATE TABLE",
        "ALTER TABLE",
        "DROP TABLE",
        "CREATE INDEX",
        "DROP INDEX",
        "CREATE SCHEMA",
        "DROP SCHEMA",
        "CREATE VIEW",
        "DROP VIEW",
        "TRUNCATE",
    ];
    let found: Vec<String> = sources("src")
        .into_iter()
        .filter(|file| {
            let code = code(file);
            structure.iter().any(|statement| code.contains(statement))
        })
        .collect();
    assert_eq!(found, none());
}

/// A migration is `YYYYMMDDHHMMSS_name.sql`, and no two share a version:
/// sqlx applies them in that order, once.
#[test]
fn migrations_are_named_by_a_unique_version() {
    let mut versions = BTreeSet::new();
    let mut count = 0;
    for entry in fs::read_dir(root().join("migrations")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        if name == "README.md" {
            continue;
        }
        let (version, rest) = name.split_once('_').unwrap_or((&name, ""));
        assert!(
            version.len() == 14
                && version.bytes().all(|b| b.is_ascii_digit())
                && rest.ends_with(".sql")
                && rest.len() > 4,
            "{name} is not YYYYMMDDHHMMSS_name.sql"
        );
        assert!(
            versions.insert(version.to_owned()),
            "{name}: version used twice"
        );
        count += 1;
    }
    assert!(count > 0);
}

// --- The router and the contract ---------------------------------------------

/// `/v1/courses/{slug}` and `/v1/courses/{course}` are the same route.
fn shape(path: &str) -> String {
    let mut shape = String::new();
    let mut inside = false;
    for c in path.chars() {
        match c {
            '{' => {
                inside = true;
                shape.push_str("{}");
            }
            '}' => inside = false,
            _ if !inside => shape.push(c),
            _ => {}
        }
    }
    shape
}

/// The paths given to `.route(` in the sources.
fn served() -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for file in sources("src") {
        let code = code(&file);
        for after in code.split(".route(").skip(1) {
            let after = after.trim_start();
            if let Some(path) = after.strip_prefix('"').and_then(|p| p.split('"').next()) {
                paths.insert(shape(path));
            }
        }
    }
    paths
}

/// The operations of `openapi.yaml`: `(method, path)`.
fn promised() -> Vec<(String, String)> {
    let contract = fs::read_to_string(root().join("docs/contract/openapi.yaml")).unwrap();
    let mut operations = Vec::new();
    let mut path = None;
    let mut in_paths = false;
    for line in contract.lines() {
        if !line.starts_with(' ') && !line.is_empty() {
            in_paths = line.starts_with("paths:");
            continue;
        }
        if !in_paths {
            continue;
        }
        if let Some(rest) = line.strip_prefix("  /") {
            path = rest.strip_suffix(':').map(|p| format!("/{p}"));
        } else if let (Some(rest), Some(path)) = (line.strip_prefix("    "), &path) {
            let method = rest.trim_end_matches(':');
            if ["get", "post", "put", "patch", "delete"].contains(&method) {
                operations.push((method.to_uppercase(), path.clone()));
            }
        }
    }
    operations
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| shape(p)).collect()
}

#[test]
fn the_router_and_the_contract_list_the_same_routes() {
    let served = served();
    let promised: BTreeSet<String> = promised().iter().map(|(_, path)| shape(path)).collect();
    assert!(promised.len() > 100, "openapi.yaml was not read");

    let missing: Vec<&String> = promised.difference(&served).collect();
    assert!(
        missing.is_empty(),
        "in openapi.yaml, not served: {missing:?}"
    );

    // Not part of the public contract.
    let internal = set(&["/", "/metrics", "/v1/game/ws"]);
    // Served and not yet in openapi.yaml. The casino is described in
    // `docs/contract/casino.md`; the ESGI routes are described nowhere.
    let undocumented = set(&[
        "/v1/casino/blackjack",
        "/v1/casino/blackjack/join",
        "/v1/casino/blackjack/tables/{id}",
        "/v1/casino/blackjack/tables/{id}/action",
        "/v1/casino/blackjack/tables/{id}/bet",
        "/v1/casino/blackjack/tables/{id}/leave",
        "/v1/casino/roulette",
        "/v1/casino/roulette/table",
        "/v1/casino/roulette/table/bets",
        "/v1/esgi/admin/courses",
        "/v1/esgi/admin/courses/{slug}",
        "/v1/esgi/courses/{slug}",
        "/v1/esgi/courses/{slug}/pdf",
        "/v1/esgi/subjects",
        "/v1/esgi/subjects/{slug}",
    ]);
    let outside: BTreeSet<String> = served
        .difference(&promised)
        .filter(|path| !internal.contains(*path))
        .cloned()
        .collect();
    assert_eq!(
        outside, undocumented,
        "a route was added without its entry in openapi.yaml, or one of the list was documented"
    );
}

/// Every route answers under `/v1`, but the probes and the well-known files.
#[test]
fn every_route_is_versioned() {
    let apart = ["/", "/healthz", "/readyz", "/livez", "/metrics"];
    let unversioned: Vec<String> = served()
        .into_iter()
        .filter(|path| {
            !path.starts_with("/v1/")
                && !path.starts_with("/.well-known/")
                && !apart.contains(&path.as_str())
        })
        .collect();
    assert_eq!(unversioned, none());
}

// --- The administration is closed ---------------------------------------------

fn administration() -> Vec<(String, String)> {
    promised()
        .into_iter()
        .filter(|(_, path)| path.starts_with("/v1/admin/"))
        .map(|(method, path)| (method, shape(&path).replace("{}", "1")))
        .collect()
}

fn call(method: &str, path: &str) -> Call {
    let call = match method {
        "GET" => Call::get(path),
        "POST" => Call::post(path),
        "PUT" => Call::put(path),
        "PATCH" => Call::patch(path),
        _ => Call::delete(path),
    };
    if method == "GET" {
        call
    } else {
        call.json(json!({}))
    }
}

#[tokio::test]
async fn no_administration_route_answers_a_visitor() {
    let Some(env) = Env::new().await else { return };
    let routes = administration();
    assert!(routes.len() > 30, "the administration routes were not read");
    for (method, path) in routes {
        let (status, _) = call(&method, &path).service().send(&env.app).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {path} without a session"
        );
    }
}

#[tokio::test]
async fn no_administration_route_answers_a_member_without_a_role() {
    let Some(env) = Env::new().await else { return };
    let member = env.member().verified().create().await;
    for (method, path) in administration() {
        let (status, _) = call(&method, &path)
            .service()
            .member(&member)
            .send(&env.app)
            .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{method} {path} as a plain member"
        );
    }
}
