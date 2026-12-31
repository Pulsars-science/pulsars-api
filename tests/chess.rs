//! End-to-end tests of online chess (`docs/chess-protocol.md`): the
//! messages over a real listener, the rows they leave, the leaderboard.
//!
//! As in `tests/game.rs`, tests that need PostgreSQL and Redis read
//! `TEST_DATABASE_URL` and `TEST_REDIS_URL` and are skipped without them
//! (unless `REQUIRE_INTEGRATION=1`). They clean up the rows they write.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use futures_util::{SinkExt as _, StreamExt as _};
use pulsars_api::auth::token::testing;
use pulsars_api::config::Config;
use pulsars_api::game::chess::ChessSettings;
use pulsars_api::game::{Game, GameSettings, season, store};
use pulsars_api::state::AppState;
use pulsars_api::{db, redis, routes};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt as _;
use uuid::Uuid;

const DEAD_POSTGRES: &str = "postgres://pulsars_api:x@127.0.0.1:1/pulsars";
const DEAD_REDIS: &str = "redis://127.0.0.1:1";
const ORIGIN: &str = "http://localhost:5173";
const KID: &str = "2026-10-ed25519-1";

fn integration_urls() -> Option<(String, String)> {
    let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
    match (var("TEST_DATABASE_URL"), var("TEST_REDIS_URL")) {
        (Some(db), Some(redis)) => Some((db, redis)),
        _ if std::env::var("REQUIRE_INTEGRATION").as_deref() == Ok("1") => {
            panic!("REQUIRE_INTEGRATION=1 but TEST_DATABASE_URL or TEST_REDIS_URL is not set")
        }
        _ => {
            eprintln!("skipped: TEST_DATABASE_URL and TEST_REDIS_URL are not set");
            None
        }
    }
}

struct Server {
    addr: SocketAddr,
    app: Router,
    state: AppState,
}

async fn server(database_url: &str, redis_url: &str, chess: ChessSettings) -> Server {
    let mut config = Config::from_vars([
        ("PULSARS_ENV", "development"),
        ("DATABASE_URL", database_url),
        ("REDIS_URL", redis_url),
        ("RATE_LIMIT_ANONYMOUS_PER_MINUTE", "1000000"),
        ("RATE_LIMIT_AUTHENTICATED_PER_MINUTE", "1000000"),
    ])
    .expect("valid test config");
    config.token_signer.get_or_insert_with(testing::signer);
    // Against the dead database, give up after 200 ms instead of 2 s.
    let db = if database_url == DEAD_POSTGRES {
        sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(200))
            .connect_lazy(DEAD_POSTGRES)
            .unwrap()
    } else {
        db::connect_lazy(&config).unwrap()
    };
    let settings = GameSettings {
        queue_tick: Duration::from_millis(100),
        waiting_every: Duration::from_millis(300),
        chess,
        ..GameSettings::default()
    };
    let state = AppState {
        http_daily: Default::default(),
        mailer: pulsars_api::mail::Mailer::recording(),
        game: Game::start(db.clone(), settings),
        db,
        redis: redis::connect(&config).unwrap(),
        config: Arc::new(config),
    };
    let app = routes::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = app
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await });
    Server { addr, app, state }
}

/// A server without PostgreSQL nor Redis: guests only.
async fn offline(chess: ChessSettings) -> Server {
    server(DEAD_POSTGRES, DEAD_REDIS, chess).await
}

impl Server {
    fn token(&self, user: i64, name: &str) -> String {
        let mut claims = testing::claims(&user.to_string(), chrono::Utc::now().timestamp());
        claims["name"] = json!(name);
        let signer = self.state.config.token_signer.as_ref().unwrap();
        testing::sign(
            &signer.key,
            &json!({"alg": "EdDSA", "typ": "JWT", "kid": KID}),
            &claims,
        )
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Value {
        let mut request = Request::get(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Body::empty()).unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap()
    }
}

/// The server on the test services, the pool, and two fresh accounts.
async fn online(chess: ChessSettings) -> Option<(Server, sqlx::PgPool, i64, i64)> {
    use fred::prelude::ClientLike as _;
    let (database_url, redis_url) = integration_urls()?;
    let url = std::env::var("TEST_MIGRATION_DATABASE_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| database_url.clone());
    let migrator = sqlx::PgPool::connect(&url).await.unwrap();
    store::migrate(&migrator).await.expect("migrations apply");
    migrator.close().await;
    let pool = sqlx::PgPool::connect(&database_url).await.unwrap();
    let server = server(&database_url, &redis_url, chess).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        server.state.redis.wait_for_connect(),
    )
    .await
    .expect("redis connects within 5 s")
    .expect("redis connects");
    let (a, b) = (account(&pool).await, account(&pool).await);
    Some((server, pool, a, b))
}

async fn account(pool: &sqlx::PgPool) -> i64 {
    let id = 900_000_000 + (Uuid::new_v4().as_u128() % 99_000_000) as i64;
    sqlx::query(
        "INSERT INTO site.users (id, pseudo, name, email, created_at, updated_at)
         VALUES ($1, 'chess' || $1, 'chess' || $1, 'chess' || $1 || '@example.invalid',
                 now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC')",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn cleanup(pool: &sqlx::PgPool, games: &[&Value], users: &[i64]) {
    let ids: Vec<Uuid> = games.iter().map(|g| uuid(g)).collect();
    for (query, by_match) in [
        ("DELETE FROM game.matches WHERE id = ANY($1)", true),
        ("DELETE FROM game.ratings WHERE user_id = ANY($1)", false),
        ("DELETE FROM site.users WHERE id = ANY($1)", false),
    ] {
        let query = sqlx::query(query);
        let query = if by_match {
            query.bind(&ids)
        } else {
            query.bind(users)
        };
        query.execute(pool).await.unwrap();
    }
}

fn uuid(game_id: &Value) -> Uuid {
    Uuid::parse_str(game_id.as_str().unwrap()).unwrap()
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Client {
    /// Opens a session with this `auth` frame.
    async fn open(server: &Server, auth: Value) -> (Client, Value) {
        let mut request = format!("ws://{}/v1/game/ws", server.addr)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert(header::ORIGIN, ORIGIN.parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let mut client = Client { ws };
        client.send(auth).await;
        let ok = client.next("auth.ok").await;
        (client, ok)
    }

    async fn account(server: &Server, user: i64, name: &str) -> Client {
        let token = server.token(user, name);
        Client::open(server, json!({"type": "auth", "token": token}))
            .await
            .0
    }

    async fn guest(server: &Server, resume: Option<&Value>) -> (Client, Value) {
        Client::open(
            server,
            json!({"type": "auth", "guest": true, "locale": "en", "resume": resume}),
        )
        .await
    }

    async fn send(&mut self, value: Value) {
        self.ws
            .send(Message::text(value.to_string()))
            .await
            .unwrap();
    }

    /// The next frame, `queue.waiting` aside, which must be of type `kind`.
    async fn next(&mut self, kind: &str) -> Value {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(15), self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("no `{kind}` frame within 15 s"))
                .expect("the socket is open")
                .expect("a valid frame");
            match message {
                Message::Text(text) => {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] == "chess.queue.waiting" && kind != "chess.queue.waiting" {
                        continue;
                    }
                    assert_eq!(frame["type"], kind, "{frame}");
                    return frame;
                }
                Message::Close(frame) => panic!("closed: {frame:?}"),
                _ => continue,
            }
        }
    }

    /// Sends `value`, which must be refused with `code`.
    async fn refused(&mut self, value: Value, code: &str) {
        self.send(value.clone()).await;
        let error = self.next("error").await;
        assert_eq!(error["code"], code, "{value} → {error}");
    }
}

fn clock(initial: u32, increment: u32) -> Value {
    json!({"initial": initial, "increment": increment})
}

fn join(initial: u32, increment: u32) -> Value {
    json!({"type": "chess.queue.join", "clock": clock(initial, increment)})
}

fn act(kind: &str, game: &Value) -> Value {
    json!({"type": kind, "game_id": game})
}

fn mv(game: &Value, ply: usize, uci: &str) -> Value {
    json!({"type": "chess.move", "game_id": game, "ply": ply, "move": uci})
}

/// A running game, the clients by color.
struct Table {
    white: Client,
    black: Client,
    /// White's `chess.game.start`.
    start: Value,
    game: Value,
    ply: usize,
}

impl Table {
    /// Reads both `chess.game.start` and seats the clients.
    async fn seat(mut a: Client, mut b: Client) -> Table {
        let start_a = a.next("chess.game.start").await;
        let start_b = b.next("chess.game.start").await;
        assert_eq!(start_a["game_id"], start_b["game_id"]);
        assert_ne!(start_a["color"], start_b["color"]);
        let (white, black, start) = if start_a["color"] == "white" {
            (a, b, start_a)
        } else {
            (b, a, start_b)
        };
        let game = start["game_id"].clone();
        Table {
            white,
            black,
            start,
            game,
            ply: 0,
        }
    }

    /// Pairs the two in the queue of a clock.
    async fn queue(mut a: Client, mut b: Client, initial: u32, increment: u32) -> Table {
        for client in [&mut a, &mut b] {
            client.send(join(initial, increment)).await;
            client.next("chess.queue.joined").await;
        }
        Table::seat(a, b).await
    }

    /// Plays the moves in turn; returns the last `chess.moved`.
    async fn play(&mut self, moves: &str) -> Value {
        let mut last = Value::Null;
        for uci in moves.split_whitespace() {
            let mover = if self.ply.is_multiple_of(2) {
                &mut self.white
            } else {
                &mut self.black
            };
            mover.send(mv(&self.game, self.ply, uci)).await;
            self.ply += 1;
            last = self.both("chess.moved").await;
            assert_eq!(last["move"], uci);
            assert_eq!(last["ply"], self.ply);
        }
        last
    }

    /// The next frame of both, the same one.
    async fn both(&mut self, kind: &str) -> Value {
        let frame = self.white.next(kind).await;
        assert_eq!(self.black.next(kind).await, frame);
        frame
    }

    /// The end, which both receive.
    async fn end(&mut self, result: Value, reason: &str) -> Value {
        let end = self.both("chess.game.end").await;
        assert_eq!(end["game_id"], self.game);
        assert_eq!(
            (&end["result"], &end["reason"]),
            (&result, &json!(reason)),
            "{end}"
        );
        end
    }
}

async fn guests(server: &Server, initial: u32, increment: u32) -> Table {
    let (a, _) = Client::guest(server, None).await;
    let (b, _) = Client::guest(server, None).await;
    Table::queue(a, b, initial, increment).await
}

// --- Without services ------------------------------------------------------

#[tokio::test]
async fn guests_play_casual_games_with_clocks_and_draw_offers() {
    let server = offline(ChessSettings::default()).await;
    let (mut a, _) = Client::guest(&server, None).await;
    let (mut b, _) = Client::guest(&server, None).await;

    a.refused(join(61, 0), "bad_request").await;
    a.send(join(180, 2)).await;
    let joined = a.next("chess.queue.joined").await;
    assert_eq!(joined["clock"], clock(180, 2));
    assert_eq!(joined["ranked"], false);
    assert_eq!(a.next("chess.queue.waiting").await["seconds"], 0);
    // Another clock is another queue; leaving answers.
    b.send(join(180, 0)).await;
    b.next("chess.queue.joined").await;
    b.send(json!({"type": "chess.queue.leave"})).await;
    b.next("chess.queue.left").await;
    b.send(join(180, 2)).await;
    b.next("chess.queue.joined").await;

    let mut t = Table::seat(a, b).await;
    let start = &t.start;
    assert_eq!(start["ranked"], false);
    assert_eq!(start["clock"], clock(180, 2));
    assert_eq!(start["white"]["guest"], true);
    assert_eq!(start["white"]["user_id"], Value::Null);
    assert_eq!(start["white"]["rating"], Value::Null);
    assert_eq!(
        start["fen"],
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
    );
    assert_eq!((&start["moves"], &start["ply"]), (&json!([]), &json!(0)));
    assert_eq!(
        (&start["white_ms"], &start["black_ms"]),
        (&json!(180_000), &json!(180_000))
    );
    assert_eq!(start["draw_offer"], Value::Null);
    assert_eq!(start["resumed"], false);
    let game = t.game.clone();

    // Out of turn, not legal, a stale ply, another game.
    t.black.refused(mv(&game, 0, "e7e5"), "illegal_move").await;
    t.white.refused(mv(&game, 0, "e2e5"), "illegal_move").await;
    let moved = t.play("e2e4").await;
    assert_eq!(moved["san"], "e4");
    assert_eq!(
        moved["fen"],
        "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
    );
    assert_eq!(moved["white_ms"], 182_000);
    t.black.refused(mv(&game, 0, "e7e5"), "illegal_move").await;
    t.black
        .refused(mv(&json!("other"), 1, "e7e5"), "not_allowed")
        .await;
    // The duels' messages do not touch a chess game.
    t.black
        .refused(
            json!({"type": "match.leave", "match_id": game}),
            "not_allowed",
        )
        .await;
    t.play("e7e5").await;

    // Declined, declined by a move, then accepted.
    t.white
        .refused(act("chess.draw.accept", &game), "not_allowed")
        .await;
    t.white.send(act("chess.draw.offer", &game)).await;
    assert_eq!(t.both("chess.draw.offered").await["by"], "white");
    t.black.send(act("chess.draw.decline", &game)).await;
    t.both("chess.draw.declined").await;
    t.white
        .refused(act("chess.draw.offer", &game), "not_allowed")
        .await;
    t.black.send(act("chess.draw.offer", &game)).await;
    assert_eq!(t.both("chess.draw.offered").await["by"], "black");
    t.white.send(mv(&game, 2, "g1f3")).await;
    t.both("chess.draw.declined").await;
    t.both("chess.moved").await;
    t.white.send(act("chess.draw.offer", &game)).await;
    t.both("chess.draw.offered").await;
    t.black.send(act("chess.draw.accept", &game)).await;
    let end = t.end(json!("draw"), "agreement").await;
    assert_eq!(end["ranked"], false);
    assert_eq!(end["ratings"], Value::Null);

    // Both are free for another game at once.
    t.white
        .send(json!({"type": "chess.room.create", "clock": clock(60, 0), "color": "random"}))
        .await;
    t.white.next("chess.room.state").await;
}

#[tokio::test]
async fn private_rooms_start_when_joined() {
    let server = offline(ChessSettings {
        room_ttl: Duration::from_millis(700),
        ..ChessSettings::default()
    })
    .await;
    let (mut host, _) = Client::guest(&server, None).await;
    let (mut friend, _) = Client::guest(&server, None).await;
    let (mut third, _) = Client::guest(&server, None).await;
    let create =
        |color: &str| json!({"type": "chess.room.create", "clock": clock(600, 5), "color": color});
    let enter = |code: &Value| json!({"type": "chess.room.join", "code": code});

    host.refused(create("green"), "bad_request").await;
    host.send(create("black")).await;
    let state = host.next("chess.room.state").await;
    assert_eq!(state["clock"], clock(600, 5));
    assert_eq!(state["color"], "black");
    let code = state["code"].clone();
    assert_eq!(code.as_str().unwrap().len(), 6);
    // One's own room again: its state.
    host.send(enter(&code)).await;
    assert_eq!(host.next("chess.room.state").await, state);
    host.refused(create("white"), "already_playing").await;
    host.refused(join(60, 0), "already_playing").await;

    friend
        .refused(enter(&json!("NOPE00")), "room_not_found")
        .await;
    // Not a room of duels.
    friend
        .refused(json!({"type": "room.join", "code": code}), "room_not_found")
        .await;
    let lower = json!(code.as_str().unwrap().to_lowercase());
    friend.send(enter(&lower)).await;
    let mut t = Table::seat(friend, host).await;
    assert_eq!(t.start["ranked"], false);
    third.refused(enter(&code), "room_full").await;
    t.black.send(act("chess.resign", &t.game)).await;
    t.end(json!("white"), "resign").await;
    third.refused(enter(&code), "room_not_found").await;

    // Left, then expired.
    third.send(create("white")).await;
    let code = third.next("chess.room.state").await["code"].clone();
    third.send(json!({"type": "chess.room.leave"})).await;
    assert_eq!(third.next("chess.room.closed").await["reason"], "left");
    t.white.refused(enter(&code), "room_not_found").await;
    third.send(create("white")).await;
    third.next("chess.room.state").await;
    assert_eq!(third.next("chess.room.closed").await["reason"], "expired");
}

#[tokio::test]
async fn one_activity_at_a_time_across_duels_and_chess() {
    let server = offline(ChessSettings::default()).await;
    let rules = json!({"duration": 60, "penalty": false});
    let duel_queue = json!({"type": "queue.join", "subject": "maths", "rules": rules});
    let duel_room = json!({"type": "room.create", "subject": "maths", "rules": rules});
    let chess_room = json!({"type": "chess.room.create", "clock": clock(60, 0), "color": "white"});

    // In a chess queue.
    let (mut a, _) = Client::guest(&server, None).await;
    a.send(join(60, 0)).await;
    a.next("chess.queue.joined").await;
    a.refused(duel_queue.clone(), "already_playing").await;
    a.refused(duel_room.clone(), "already_playing").await;
    // The same clock keeps the place; a room leaves the queue.
    a.send(join(60, 0)).await;
    a.next("chess.queue.joined").await;
    a.send(chess_room.clone()).await;
    a.next("chess.queue.left").await;
    a.next("chess.room.state").await;
    // In a chess room.
    a.refused(duel_queue.clone(), "already_playing").await;
    a.refused(duel_room.clone(), "already_playing").await;

    // In a duel queue, then a duel room.
    let (mut b, _) = Client::guest(&server, None).await;
    b.send(duel_queue.clone()).await;
    b.next("queue.joined").await;
    b.refused(join(60, 0), "already_playing").await;
    b.refused(chess_room.clone(), "already_playing").await;
    b.send(json!({"type": "queue.leave"})).await;
    b.next("queue.left").await;
    b.send(duel_room.clone()).await;
    let room = b.next("room.state").await;
    b.refused(join(60, 0), "already_playing").await;

    // In a chess game.
    let mut t = guests(&server, 300, 3).await;
    t.white.refused(duel_queue, "already_playing").await;
    t.white.refused(duel_room, "already_playing").await;
    t.black
        .refused(
            json!({"type": "room.join", "code": room["code"]}),
            "already_playing",
        )
        .await;
    t.black.refused(join(300, 3), "already_playing").await;

    // In a duel.
    let (mut c, _) = Client::guest(&server, None).await;
    c.send(json!({"type": "room.join", "code": room["code"]}))
        .await;
    c.next("room.state").await;
    b.next("room.state").await;
    b.send(json!({"type": "room.start"})).await;
    let duel = c.next("match.start").await["match_id"].clone();
    c.refused(join(60, 0), "already_playing").await;
    c.refused(chess_room, "already_playing").await;
    c.refused(act("chess.resign", &duel), "not_allowed").await;
}

#[tokio::test]
async fn a_player_comes_back_to_the_game() {
    let server = offline(ChessSettings {
        grace: Duration::from_millis(1500),
        ..ChessSettings::default()
    })
    .await;
    let (mut a, _) = Client::guest(&server, None).await;
    let (mut b, ok_b) = Client::guest(&server, None).await;
    // In a room, `a` is White.
    a.send(json!({"type": "chess.room.create", "clock": clock(300, 3), "color": "white"}))
        .await;
    let code = a.next("chess.room.state").await["code"].clone();
    b.send(json!({"type": "chess.room.join", "code": code}))
        .await;
    let mut t = Table::seat(a, b).await;
    t.play("e2e4 e7e5").await;
    t.black.send(act("chess.draw.offer", &t.game)).await;
    t.both("chess.draw.offered").await;

    // White's clock runs meanwhile.
    tokio::time::sleep(Duration::from_millis(20)).await;
    t.black.ws.close(None).await.unwrap();
    let gone = t.white.next("player.disconnected").await;
    assert_eq!(gone["game_id"], t.game);
    assert_eq!(gone["color"], "black");
    let grace = gone["grace_until"].as_i64().unwrap() - chrono::Utc::now().timestamp_millis();
    assert!((1..=1500).contains(&grace), "{grace}");

    let (back, ok) = Client::guest(&server, Some(&ok_b["resume"])).await;
    assert_eq!(ok["player"]["name"], t.start["black"]["name"]);
    t.black = back;
    let again = t.black.next("chess.game.start").await;
    assert_eq!(again["resumed"], true);
    assert_eq!(again["game_id"], t.game);
    assert_eq!(again["color"], "black");
    assert_eq!(again["moves"], json!(["e2e4", "e7e5"]));
    assert_eq!(again["ply"], 2);
    assert_eq!(again["draw_offer"], "black");
    assert!(again["white_ms"].as_i64().unwrap() < 303_000, "{again}");
    assert_eq!(t.white.next("player.reconnected").await["color"], "black");
    t.white.send(act("chess.draw.decline", &t.game)).await;
    t.both("chess.draw.declined").await;
    t.play("g1f3 b8c6").await;

    // Gone for good: the game is lost.
    t.white.ws.close(None).await.unwrap();
    t.black.next("player.disconnected").await;
    let end = t.black.next("chess.game.end").await;
    assert_eq!(
        (&end["result"], &end["reason"]),
        (&json!("black"), &json!("abandon"))
    );
}

// --- With PostgreSQL and Redis ---------------------------------------------

#[tokio::test]
async fn a_ranked_game_ends_in_mate_and_is_stored() {
    let Some((server, pool, ida, idb)) = online(ChessSettings::default()).await else {
        return;
    };
    let a = Client::account(&server, ida, "alice").await;
    let b = Client::account(&server, idb, "bob").await;
    let mut t = Table::queue(a, b, 600, 5).await;
    assert_eq!(t.start["ranked"], true);
    assert_eq!(t.start["white"]["rating"], 1500);
    let id_of =
        |color: &str| -> i64 { t.start[color]["user_id"].as_str().unwrap().parse().unwrap() };
    let (white, black) = (id_of("white"), id_of("black"));
    let mut both = [white, black];
    both.sort_unstable();
    let mut expected = [ida, idb];
    expected.sort_unstable();
    assert_eq!(both, expected);

    let last = t.play("f2f3 e7e5 g2g4 d8h4").await;
    assert_eq!(last["san"], "Qh4#");
    let end = t.end(json!("black"), "checkmate").await;
    assert_eq!(end["ranked"], true);
    assert_eq!(end["ratings"]["white"]["before"], 1500);
    let (lost, won) = (
        end["ratings"]["white"]["after"].as_i64().unwrap(),
        end["ratings"]["black"]["after"].as_i64().unwrap(),
    );
    assert!(lost < 1400 && won > 1600, "{end}");

    let id = uuid(&t.game);
    let row: (String, bool, String, Value, String) = sqlx::query_as(
        "SELECT mode, ranked, subject, rules, end_reason FROM game.matches WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "chess".to_owned(),
            true,
            "chess".to_owned(),
            clock(600, 5),
            "completed".to_owned()
        )
    );
    let seats: Vec<(i16, i64, i32, i16, String, i32)> = sqlx::query_as(
        "SELECT seat, user_id, score, rank, outcome, rating_after FROM game.match_players
          WHERE match_id = $1 ORDER BY seat",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        seats,
        [
            (0, white, 0, 2, "loss".to_owned(), lost as i32),
            (1, black, 1, 1, "win".to_owned(), won as i32)
        ]
    );
    let game: (String, String, String, String) = sqlx::query_as(
        "SELECT moves, result, reason, final_fen FROM game.chess_games WHERE match_id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        game,
        (
            "f2f3 e7e5 g2g4 d8h4".to_owned(),
            "black".to_owned(),
            "checkmate".to_owned(),
            last["fen"].as_str().unwrap().to_owned()
        )
    );
    // XP, as for a duel; no brains.
    let results: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, outcome::text FROM site.game_results
          WHERE match_id = $1 AND mode = 'chess' AND ranked ORDER BY user_id",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        results,
        both.map(|u| (u, if u == black { "win" } else { "loss" }.to_owned()))
    );
    let xp: i32 = sqlx::query_scalar("SELECT total FROM site.member_xp WHERE user_id = $1")
        .bind(black)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(xp, 8, "3 for the game, 5 for the win");
    let brains: i64 =
        sqlx::query_scalar("SELECT count(*) FROM site.cerveaux_mouvements WHERE user_id = ANY($1)")
            .bind(both)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(brains, 0);

    let board = server
        .get("/v1/game/leaderboard?subject=chess&limit=100", None)
        .await;
    assert_eq!(board["subject"], "chess");
    let leader = board["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["user_id"] == json!(black.to_string()))
        .expect("the winner is listed");
    assert_eq!(leader["rating"], won);
    assert_eq!((&leader["games"], &leader["wins"]), (&json!(1), &json!(1)));

    let me = server
        .get("/v1/game/me", Some(&server.token(black, "x")))
        .await;
    assert_eq!(me["brains"], 0);
    assert_eq!(me["ratings"][0]["subject"], "chess");
    assert_eq!(me["ratings"][0]["rating"], won);
    let recent = &me["recent"][0];
    assert_eq!(recent["match_id"], t.game);
    assert_eq!(
        (&recent["mode"], &recent["subject"]),
        (&json!("chess"), &json!("chess"))
    );
    assert_eq!(recent["rules"], clock(600, 5));
    assert_eq!(recent["opponents"].as_array().unwrap().len(), 1);

    // The admin statistics count the game, apart from the duels.
    let mut claims = testing::claims("1", chrono::Utc::now().timestamp());
    claims["roles"] = json!(["admin"]);
    let stats = server
        .get(
            "/v1/game/admin/stats?days=2",
            Some(&routes::token::sign(
                server.state.config.token_signer.as_ref().unwrap(),
                &claims,
            )),
        )
        .await;
    let played: i64 = stats["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| day["chess"].as_i64().unwrap())
        .sum();
    assert!(played >= 1, "{stats}");
    assert_eq!(stats["subjects"].as_array().unwrap().len(), 5);
    for entry in stats["rules"].as_array().unwrap() {
        assert!(entry["rules"].get("initial").is_none(), "{entry}");
    }

    // A season close leaves the chess rating alone.
    let mut tx = pool.begin().await.unwrap();
    let done = season::close_due(&mut tx, "2002-02-01T00:00:00Z".parse().unwrap())
        .await
        .unwrap();
    assert!(done.iter().all(|(subject, _)| subject.key() != "chess"));
    let rating: f64 = sqlx::query_scalar(
        "SELECT rating FROM game.ratings WHERE user_id = $1 AND subject = 'chess'",
    )
    .bind(black)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(rating.round() as i64, won);
    tx.rollback().await.unwrap();

    cleanup(&pool, &[&t.game], &both).await;
}

#[tokio::test]
async fn resignations_draws_and_flags_are_stored() {
    let short = ChessSettings {
        initial: Some(Duration::from_millis(1200)),
        ..ChessSettings::default()
    };
    let Some((server, pool, ida, idb)) = online(short).await else {
        return;
    };
    let mut a = Client::account(&server, ida, "alice").await;
    let mut b = Client::account(&server, idb, "bob").await;
    let mut games = Vec::new();
    for (reason, end_reason, result) in [
        ("resign", "forfeit", "black"),
        ("agreement", "completed", "draw"),
        ("timeout", "timeout", "black"),
    ] {
        // In rooms: colors chosen, no rating.
        a.send(json!({"type": "chess.room.create", "clock": clock(60, 0), "color": "white"}))
            .await;
        let code = a.next("chess.room.state").await["code"].clone();
        b.send(json!({"type": "chess.room.join", "code": code}))
            .await;
        let mut t = Table::seat(a, b).await;
        t.play("e2e4 e7e5").await;
        match reason {
            "resign" => t.white.send(act("chess.resign", &t.game)).await,
            "agreement" => {
                t.white.send(act("chess.draw.offer", &t.game)).await;
                t.both("chess.draw.offered").await;
                t.black.send(act("chess.draw.accept", &t.game)).await;
            }
            _ => {}
        }
        let end = t.end(json!(result), reason).await;
        assert_eq!(end["ranked"], false);
        assert_eq!(end["ratings"], Value::Null);
        if reason == "timeout" {
            assert_eq!(end["white_ms"], 0);
        }
        let stored: (String, String, String) = sqlx::query_as(
            "SELECT m.end_reason, g.result, g.reason
               FROM game.matches m JOIN game.chess_games g ON g.match_id = m.id
              WHERE m.id = $1",
        )
        .bind(uuid(&t.game))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            stored,
            (end_reason.to_owned(), result.to_owned(), reason.to_owned())
        );
        games.push(t.game);
        (a, b) = (t.white, t.black);
    }
    let rated: i64 =
        sqlx::query_scalar("SELECT count(*) FROM game.ratings WHERE user_id = ANY($1)")
            .bind([ida, idb])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rated, 0, "rooms are casual");
    cleanup(&pool, &games.iter().collect::<Vec<_>>(), &[ida, idb]).await;
}

#[tokio::test]
async fn a_game_that_never_starts_is_aborted() {
    let hasty = ChessSettings {
        first_move: Duration::from_millis(300),
        ..ChessSettings::default()
    };
    let Some((server, pool, ida, idb)) = online(hasty).await else {
        return;
    };
    let a = Client::account(&server, ida, "alice").await;
    let b = Client::account(&server, idb, "bob").await;
    let mut t = Table::queue(a, b, 60, 0).await;
    t.play("e2e4").await;
    let end = t.end(Value::Null, "aborted").await;
    assert_eq!(end["ranked"], false);
    assert_eq!(end["ratings"], Value::Null);
    let stored: (String, bool, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT end_reason, ranked,
                (SELECT count(*) FROM game.match_players WHERE match_id = m.id),
                (SELECT count(*) FROM game.chess_games WHERE match_id = m.id),
                (SELECT count(*) FROM site.game_results WHERE match_id = m.id),
                (SELECT count(*) FROM game.ratings WHERE user_id = ANY($2))
           FROM game.matches m WHERE id = $1",
    )
    .bind(uuid(&t.game))
    .bind([ida, idb])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, ("void".to_owned(), false, 0, 0, 0, 0));
    cleanup(&pool, &[&t.game], &[ida, idb]).await;
}
