//! `/v1/casino`: roulette and blackjack with brains (`docs/contract/casino.md`).
//!
//! Signed-in players only (a game token whose `sub` is an account). Every
//! stake is debited and every winning credited in the brains ledger, in
//! the transaction that draws the result, with `raison = 'casino'` and keys
//! `roulette:<id>:mise|gain`, `blackjack:<id>:mise|double|double2|split|gain`. A stake
//! larger than the balance is refused (409 `insufficient_brains`).

use std::time::{Duration, Instant};

use axum::extract::{OriginalUri, Path, RawQuery, State};
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::site::ok;
use crate::auth::{self, AuthUser};
use crate::casino::blackjack::{self, Action, Outcome};
use crate::casino::random_below;
use crate::casino::roulette::{self, Bet};
use crate::casino::salle::{Phase, Play, SALLE, SEATS, Sitter, TableState};
use crate::casino::tapis::{self, TAPIS};
use crate::db::{brains, members};
use crate::error::{ApiError, ParameterError};
use crate::extract::Json;
use crate::state::AppState;

/// The ledger's reason for every casino movement.
const REASON: &str = "casino";

/// The largest total stake of one request, so that any winning (36 times a
/// roulette stake at most) fits in a ledger amount.
pub const MAX_STAKE: i64 = 50_000_000;

/// The account behind the token; a guest may not play.
fn player(claims: &auth::token::Claims, path: &str) -> Result<i64, ApiError> {
    auth::user_id(&claims.sub).ok_or_else(|| ApiError::Forbidden {
        detail: "Sign in to play at the casino.".to_owned(),
        instance: Some(path.to_owned()),
    })
}

fn gone(path: &str) -> ApiError {
    ApiError::NotFound {
        detail: "The account of this token no longer exists.".to_owned(),
        instance: Some(path.to_owned()),
    }
}

fn insufficient(balance: i64, stake: i64) -> ApiError {
    ApiError::Conflict {
        reason: "insufficient_brains",
        detail: format!("This stake ({stake}) is more than your balance ({balance})."),
    }
}

fn field(name: &str, code: &'static str, detail: &str) -> ApiError {
    ApiError::InvalidFields(vec![ParameterError::field(name, code, detail)])
}

fn random_failed() -> ApiError {
    ApiError::Internal("the random generator failed".to_owned())
}

/// Writes one ledger movement of the casino (nothing for 0).
async fn movement(
    conn: &mut PgConnection,
    user_id: i64,
    amount: i64,
    key: &str,
    details: serde_json::Value,
) -> Result<(), ApiError> {
    let amount = i32::try_from(amount)
        .map_err(|_| ApiError::Internal(format!("casino amount out of range: {amount}")))?;
    brains::credit(conn, user_id, amount, REASON, key, details, Utc::now()).await?;
    Ok(())
}

// --- Roulette ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpinBody {
    pub bets: Vec<Bet>,
}

#[derive(Debug, Serialize)]
struct SettledBet {
    #[serde(flatten)]
    bet: Bet,
    /// What the bet gave back (stake included), 0 when lost.
    payout: i64,
}

#[derive(Debug, Serialize)]
struct Spin {
    id: String,
    number: u8,
    color: &'static str,
    bets: Vec<SettledBet>,
    staked: i64,
    won: i64,
    balance: i64,
}

/// `POST /v1/casino/roulette`: one spin, with all its bets.
pub async fn roulette(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<SpinBody>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;

    if body.bets.is_empty() {
        return Err(field("bets", "empty", "Place at least one bet."));
    }
    if body.bets.len() > roulette::MAX_BETS {
        return Err(field("bets", "too_many", "At most 40 bets per spin."));
    }
    let mut staked: i64 = 0;
    for (i, bet) in body.bets.iter().enumerate() {
        if let Err((code, detail)) = roulette::check(bet) {
            return Err(field(&format!("bets/{i}"), code, detail));
        }
        staked = staked.saturating_add(bet.amount);
    }
    if staked > MAX_STAKE {
        return Err(field("bets", "too_large", "The total stake is too large."));
    }

    let number = random_below(37)
        .and_then(|n| u8::try_from(n).ok())
        .ok_or_else(random_failed)?;
    let settled: Vec<SettledBet> = body
        .bets
        .iter()
        .map(|bet| SettledBet {
            bet: *bet,
            payout: roulette::payout(bet, number),
        })
        .collect();
    let won: i64 = settled.iter().map(|b| b.payout).sum();

    let id = Uuid::now_v7();
    let mut tx = state.db.begin().await?;
    let balance = brains::lock_balance(&mut tx, user_id)
        .await?
        .ok_or_else(|| gone(path))?;
    if staked > balance {
        return Err(insufficient(balance, staked));
    }
    let details = json!({"game": "roulette", "spin": id.to_string(), "number": number});
    movement(
        &mut tx,
        user_id,
        -staked,
        &format!("roulette:{id}:mise"),
        details.clone(),
    )
    .await?;
    movement(
        &mut tx,
        user_id,
        won,
        &format!("roulette:{id}:gain"),
        details,
    )
    .await?;
    tx.commit().await?;

    Ok(ok(Spin {
        id: id.to_string(),
        number,
        color: roulette::color(number),
        bets: settled,
        staked,
        won,
        balance: balance - staked + won,
    }))
}

// --- Roulette, the shared table ------------------------------------------------

#[derive(Debug, Serialize)]
struct TableBet {
    #[serde(flatten)]
    bet: Bet,
    /// Once the number is out: what the bet gave back (stake included).
    payout: Option<i64>,
}

#[derive(Debug, Serialize)]
struct RoulettePlayer {
    name: String,
    avatar_url: Option<String>,
    me: bool,
    ready: bool,
    bets: Vec<TableBet>,
    staked: i64,
    /// Once the number is out: what the bets gave back (stakes included).
    won: Option<i64>,
    /// The bets were not played: the balance no longer covered them.
    void: bool,
}

#[derive(Debug, Serialize)]
struct RouletteTable {
    round: String,
    version: u64,
    phase: tapis::Phase,
    /// `null` while no bet lies on the table.
    remaining_ms: Option<u64>,
    number: Option<u8>,
    color: Option<&'static str>,
    /// The last numbers, newest first.
    history: Vec<u8>,
    players: Vec<RoulettePlayer>,
    balance: i64,
}

fn roulette_table_view(st: &tapis::TableState, user_id: i64, balance: i64) -> RouletteTable {
    let now = Instant::now();
    let players = st
        .players
        .iter()
        // Those at the table, and the bets of those who just left.
        .filter(|p| {
            p.user_id == user_id
                || !p.bets.is_empty()
                || now.duration_since(p.seen) < tapis::WATCHING
        })
        .map(|p| RoulettePlayer {
            name: p.name.clone(),
            avatar_url: p.avatar_url.clone(),
            me: p.user_id == user_id,
            ready: p.ready,
            bets: p
                .bets
                .iter()
                .map(|bet| TableBet {
                    bet: *bet,
                    payout: st
                        .number
                        .filter(|_| !p.void)
                        .map(|number| roulette::payout(bet, number)),
                })
                .collect(),
            staked: p.staked(),
            won: p.won,
            void: p.void,
        })
        .collect();
    RouletteTable {
        round: st.round.to_string(),
        version: st.version,
        phase: st.phase,
        remaining_ms: st.until.map(|until| {
            u64::try_from(until.saturating_duration_since(now).as_millis()).unwrap_or(0)
        }),
        number: st.number,
        color: st.number.map(roulette::color),
        history: st.history.iter().copied().collect(),
        players,
        balance,
    }
}

/// Sits the player at the shared table (their name and avatar, read once).
async fn at_the_table(
    state: &AppState,
    claims: &auth::token::Claims,
    user_id: i64,
) -> Result<(), ApiError> {
    TAPIS.start(&state.db);
    if TAPIS.state.lock().await.present(user_id, Instant::now()) {
        return Ok(());
    }
    let member = members::find_by_id_brief(&state.db, user_id).await?;
    let name = member
        .as_ref()
        .map(|m| m.0.clone())
        .or_else(|| claims.name.clone())
        .unwrap_or_else(|| format!("#{user_id}"));
    let avatar =
        super::game::avatar_url(member.and_then(|m| m.1), &state.config.public_storage_url);
    let mut st = TAPIS.state.lock().await;
    st.sit(user_id, name, avatar, Instant::now());
    st.changed(&TAPIS.version);
    Ok(())
}

/// `GET /v1/casino/roulette/table?since=<version>`: the shared table. With
/// `since`, waits (up to 8 s) until the table changes past that version.
pub async fn roulette_table(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let user_id = player(&claims, uri.path())?;
    at_the_table(&state, &claims, user_id).await?;
    let since: Option<u64> = query
        .as_deref()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("since=")))
        .and_then(|v| v.parse().ok());
    if let Some(since) = since {
        let mut rx = TAPIS.version.subscribe();
        if *rx.borrow() <= since {
            let _ = tokio::time::timeout(LONG_POLL, rx.wait_for(|v| *v > since)).await;
        }
    }
    let balance = i64::from(members::brains(&state.db, user_id).await?);
    let mut st = TAPIS.state.lock().await;
    st.present(user_id, Instant::now());
    Ok(ok(roulette_table_view(&st, user_id, balance)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableBetsBody {
    pub bets: Vec<Bet>,
    /// Ready for the wheel: it starts once every bettor at the table is.
    #[serde(default)]
    pub ready: bool,
}

/// `POST /v1/casino/roulette/table/bets`: the player's bets of this round,
/// all of them (an empty list takes them back). Nothing is debited before
/// the number is drawn.
pub async fn roulette_table_bets(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<TableBetsBody>,
) -> Result<Response, ApiError> {
    let user_id = player(&claims, uri.path())?;
    if body.bets.len() > roulette::MAX_BETS {
        return Err(field("bets", "too_many", "At most 40 bets per spin."));
    }
    let mut staked: i64 = 0;
    for (i, bet) in body.bets.iter().enumerate() {
        if let Err((code, detail)) = roulette::check(bet) {
            return Err(field(&format!("bets/{i}"), code, detail));
        }
        staked = staked.saturating_add(bet.amount);
    }
    if staked > MAX_STAKE {
        return Err(field("bets", "too_large", "The total stake is too large."));
    }
    at_the_table(&state, &claims, user_id).await?;
    let balance = i64::from(members::brains(&state.db, user_id).await?);
    if staked > balance {
        return Err(insufficient(balance, staked));
    }
    let mut st = TAPIS.state.lock().await;
    if !st.place(user_id, body.bets, body.ready, Instant::now()) {
        return Err(field(
            "bets",
            "not_open",
            "The bets are closed for this round.",
        ));
    }
    st.changed(&TAPIS.version);
    Ok(ok(roulette_table_view(&st, user_id, balance)))
}

// --- Blackjack, several players ----------------------------------------------

/// How long a reader waits for the table to change before an answer:
/// under the API's request timeout (`REQUEST_TIMEOUT_SECS`, 10 s).
const LONG_POLL: Duration = Duration::from_secs(8);

#[derive(Debug, Serialize)]
struct LevelView {
    #[serde(flatten)]
    table: blackjack::Table,
    /// Tables open at this level, and the people sitting at them.
    open_tables: usize,
    people: usize,
}

#[derive(Debug, Serialize)]
struct MySeat {
    table_id: String,
    table: &'static str,
}

#[derive(Debug, Serialize)]
struct Lobby {
    tables: Vec<LevelView>,
    /// Where the player sits, if anywhere.
    seat: Option<MySeat>,
    balance: i64,
}

/// `GET /v1/casino/blackjack`: the levels, how busy they are, where the
/// player sits, the balance.
pub async fn blackjack_lobby(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let user_id = player(&claims, uri.path())?;
    SALLE.recover(&state.db).await?;
    let counts = SALLE.counts().await;
    let seat = SALLE.seat_of(user_id).await.map(|(id, table)| MySeat {
        table_id: id.to_string(),
        table,
    });
    Ok(ok(Lobby {
        tables: blackjack::TABLES
            .iter()
            .map(|t| {
                let (open_tables, people) = counts.get(t.slug).copied().unwrap_or_default();
                LevelView {
                    table: *t,
                    open_tables,
                    people,
                }
            })
            .collect(),
        seat,
        balance: i64::from(members::brains(&state.db, user_id).await?),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinBody {
    pub table: String,
}

/// `POST /v1/casino/blackjack/join`: a seat at a table of this level.
pub async fn blackjack_join(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<JoinBody>,
) -> Result<Response, ApiError> {
    let user_id = player(&claims, uri.path())?;
    let level = blackjack::table(&body.table)
        .ok_or_else(|| field("table", "unknown", "There is no table with this name."))?;
    SALLE.recover(&state.db).await?;
    let member = members::find_by_id_brief(&state.db, user_id).await?;
    let pseudo = member
        .as_ref()
        .map(|m| m.0.clone())
        .or_else(|| claims.name.clone())
        .unwrap_or_else(|| format!("#{user_id}"));
    let avatar =
        super::game::avatar_url(member.and_then(|m| m.1), &state.config.public_storage_url);
    let id = SALLE.join(&state.db, level, user_id, &pseudo, avatar).await;
    Ok(ok(MySeat {
        table_id: id.to_string(),
        table: level.slug,
    }))
}

#[derive(Debug, Serialize)]
struct SeatView {
    index: usize,
    /// `person` or `bot`.
    kind: &'static str,
    name: String,
    /// A person's profile picture, if they have one.
    avatar_url: Option<String>,
    /// A bot's pixel avatar, drawn at random when it sat down.
    avatar_seed: Option<u32>,
    me: bool,
    bet: Option<i64>,
    cards: Vec<CardView>,
    total: u32,
    soft: bool,
    doubled: bool,
    done: bool,
    outcome: Option<Outcome>,
    payout: Option<i64>,
    /// The second hand, once the seat has split (the fields above are the
    /// first hand's).
    split: Option<SplitView>,
    /// The hand being played: 0, or 1 for the second hand of a split.
    hand: usize,
}

#[derive(Debug, Serialize)]
struct SplitView {
    cards: Vec<CardView>,
    total: u32,
    soft: bool,
    doubled: bool,
    done: bool,
    outcome: Option<Outcome>,
    payout: Option<i64>,
}

#[derive(Debug, Serialize)]
struct DealerView {
    cards: Vec<CardView>,
    hidden: usize,
    total: u32,
    soft: bool,
}

#[derive(Debug, Serialize)]
struct TableView {
    id: String,
    table: &'static str,
    version: u64,
    phase: Phase,
    /// What is left of the phase or of the current turn.
    remaining_ms: u64,
    /// The seat whose turn it is.
    turn: Option<usize>,
    dealer: DealerView,
    seats: Vec<Option<SeatView>>,
    my_seat: Option<usize>,
    /// What the player may do now: `bet`, `hit`, `stand`, `double`, `split`.
    actions: Vec<&'static str>,
    balance: i64,
}

fn table_view(st: &TableState, user_id: i64, balance: i64) -> TableView {
    let now = Instant::now();
    let mine = st.person_seat(user_id);
    let shown: &[blackjack::Card] = if st.phase == Phase::Playing {
        &st.dealer[..1.min(st.dealer.len())]
    } else {
        &st.dealer
    };
    let (dealer_total, dealer_soft) = blackjack::total(shown);
    let seats = (0..SEATS)
        .map(|i| {
            st.seats[i].as_ref().map(|seat| {
                let (kind, name, avatar_url, avatar_seed) = match &seat.sitter {
                    Sitter::Person {
                        pseudo, avatar_url, ..
                    } => ("person", pseudo.clone(), avatar_url.clone(), None),
                    Sitter::Bot {
                        name, avatar_seed, ..
                    } => ("bot", (*name).to_owned(), None, Some(*avatar_seed)),
                };
                let play = seat.play.clone().unwrap_or_default();
                let (total, soft) = blackjack::total(&play.cards);
                SeatView {
                    index: i,
                    kind,
                    name,
                    avatar_url,
                    avatar_seed,
                    me: mine == Some(i),
                    bet: seat.play.as_ref().map(|p| p.bet),
                    cards: cards(&play.cards),
                    total,
                    soft,
                    doubled: play.doubled,
                    done: play.done,
                    outcome: play.outcome,
                    payout: play.payout,
                    split: play.split.as_ref().map(|s| {
                        let (total, soft) = blackjack::total(&s.cards);
                        SplitView {
                            cards: cards(&s.cards),
                            total,
                            soft,
                            doubled: s.doubled,
                            done: s.done,
                            outcome: s.outcome,
                            payout: s.payout,
                        }
                    }),
                    hand: play.active(),
                }
            })
        })
        .collect();
    let mut actions = Vec::new();
    if let Some(i) = mine {
        if st.phase == Phase::Betting && st.seats[i].as_ref().is_some_and(|s| s.play.is_none()) {
            actions.push("bet");
        }
        for (action, code) in [
            (Action::Hit, "hit"),
            (Action::Stand, "stand"),
            (Action::Double, "double"),
            (Action::Split, "split"),
        ] {
            if st.open_action(i, action) {
                actions.push(code);
            }
        }
    }
    TableView {
        id: st.id.to_string(),
        table: st.level.slug,
        version: st.version,
        phase: st.phase,
        remaining_ms: u64::try_from(st.until.saturating_duration_since(now).as_millis())
            .unwrap_or(0),
        turn: st.turn,
        dealer: DealerView {
            cards: cards(shown),
            hidden: st.dealer.len() - shown.len(),
            total: dealer_total,
            soft: dealer_soft,
        },
        seats,
        my_seat: mine,
        actions,
        balance,
    }
}

fn cards(cards: &[blackjack::Card]) -> Vec<CardView> {
    cards
        .iter()
        .map(|c| CardView {
            rank: blackjack::rank(*c),
            suit: blackjack::suit(*c),
        })
        .collect()
}

#[derive(Debug, Serialize)]
struct CardView {
    rank: &'static str,
    suit: &'static str,
}

fn no_table(path: &str) -> ApiError {
    ApiError::NotFound {
        detail: "This table is closed, or you do not sit at it.".to_owned(),
        instance: Some(path.to_owned()),
    }
}

fn table_id(id: &str, path: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| no_table(path))
}

/// Marks the person as present, and gives their seat.
fn present(st: &mut TableState, user_id: i64) -> Option<usize> {
    let seat = st.person_seat(user_id)?;
    if let Some(s) = st.seats[seat].as_mut()
        && let Sitter::Person { seen, .. } = &mut s.sitter
    {
        *seen = Instant::now();
    }
    Some(seat)
}

/// `GET /v1/casino/blackjack/tables/{id}?since=<version>`: the table. With
/// `since`, waits (up to 8 s) until the table changes past that version.
pub async fn blackjack_view(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let ctl = SALLE
        .get(table_id(&id, path)?)
        .ok_or_else(|| no_table(path))?;
    let since: Option<u64> = query
        .as_deref()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("since=")))
        .and_then(|v| v.parse().ok());
    if let Some(since) = since {
        let mut rx = ctl.version.subscribe();
        if *rx.borrow() <= since {
            let _ = tokio::time::timeout(LONG_POLL, rx.wait_for(|v| *v > since)).await;
        }
    }
    let balance = i64::from(members::brains(&state.db, user_id).await?);
    let mut st = ctl.state.lock().await;
    if st.closed || present(&mut st, user_id).is_none() {
        return Err(no_table(path));
    }
    Ok(ok(table_view(&st, user_id, balance)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BetBody {
    pub bet: i64,
}

/// `POST /v1/casino/blackjack/tables/{id}/bet`: the bet for this round.
pub async fn blackjack_bet(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Json(body): Json<BetBody>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let ctl = SALLE
        .get(table_id(&id, path)?)
        .ok_or_else(|| no_table(path))?;
    let mut st = ctl.state.lock().await;
    let seat = present(&mut st, user_id).ok_or_else(|| no_table(path))?;
    if st.phase != Phase::Betting || st.seats[seat].as_ref().is_some_and(|s| s.play.is_some()) {
        return Err(field("bet", "not_open", "Bets are closed for this round."));
    }
    let level = st.level;
    if body.bet < level.min_bet {
        return Err(field(
            "bet",
            "below_minimum",
            &format!("The minimum bet at this table is {}.", level.min_bet),
        ));
    }
    if level.max_bet.is_some_and(|max| body.bet > max) || body.bet > MAX_STAKE / 2 {
        return Err(field(
            "bet",
            "above_maximum",
            "This bet is over the table's maximum.",
        ));
    }
    let bet = i32::try_from(body.bet)
        .map_err(|_| field("bet", "above_maximum", "This bet is too large."))?;

    let row = Uuid::now_v7();
    let mut tx = state.db.begin().await?;
    let balance = brains::lock_balance(&mut tx, user_id)
        .await?
        .ok_or_else(|| gone(path))?;
    if body.bet > balance {
        return Err(insufficient(balance, body.bet));
    }
    sqlx::query(
        "INSERT INTO game.casino_blackjack (id, user_id, table_slug, bet, state)
         VALUES ($1, $2, $3, $4, '{}'::jsonb)",
    )
    .bind(row)
    .bind(user_id)
    .bind(level.slug)
    .bind(bet)
    .execute(&mut *tx)
    .await?;
    movement(
        &mut tx,
        user_id,
        -body.bet,
        &format!("blackjack:{row}:mise"),
        json!({"game": "blackjack", "hand": row.to_string(), "table": st.id.to_string()}),
    )
    .await?;
    tx.commit().await?;

    if let Some(s) = st.seats[seat].as_mut() {
        s.play = Some(Play {
            bet: body.bet,
            row: Some(row),
            ..Play::default()
        });
    }
    st.changed(&ctl.version);
    Ok(ok(table_view(&st, user_id, balance - body.bet)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionBody {
    pub action: Action,
}

/// `POST /v1/casino/blackjack/tables/{id}/action`: hit, stand, double or
/// split, on the player's turn.
pub async fn blackjack_action(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Json(body): Json<ActionBody>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let ctl = SALLE
        .get(table_id(&id, path)?)
        .ok_or_else(|| no_table(path))?;
    let mut st = ctl.state.lock().await;
    let seat = present(&mut st, user_id).ok_or_else(|| no_table(path))?;
    if !st.open_action(seat, body.action) {
        return Err(field(
            "action",
            "not_allowed",
            "This action is not open now.",
        ));
    }
    // A double or a split puts the bet on the table once more.
    if matches!(body.action, Action::Double | Action::Split) {
        let (bet, row, second, staked) = st.seats[seat]
            .as_ref()
            .and_then(|s| s.play.as_ref())
            .map(|p| (p.bet, p.row, p.active() == 1, p.staked()))
            .unwrap_or_default();
        let row = row.ok_or_else(|| no_table(path))?;
        let key = match (body.action, second) {
            (Action::Split, _) => "split",
            (_, false) => "double",
            (_, true) => "double2",
        };
        let mut tx = state.db.begin().await?;
        let balance = brains::lock_balance(&mut tx, user_id)
            .await?
            .ok_or_else(|| gone(path))?;
        if bet > balance {
            return Err(insufficient(balance, bet));
        }
        movement(
            &mut tx,
            user_id,
            -bet,
            &format!("blackjack:{row}:{key}"),
            json!({"game": "blackjack", "hand": row.to_string()}),
        )
        .await?;
        // For a refund if the API stops before the end of the round.
        sqlx::query(
            "UPDATE game.casino_blackjack
                SET state = jsonb_set(state, '{staked}', to_jsonb($2::bigint)) WHERE id = $1",
        )
        .bind(row)
        .bind(staked + bet)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    st.act(seat, body.action, Instant::now());
    st.changed(&ctl.version);
    let balance = i64::from(members::brains(&state.db, user_id).await?);
    Ok(ok(table_view(&st, user_id, balance)))
}

/// `POST /v1/casino/blackjack/tables/{id}/leave`: gets up. With a hand in
/// play, after the round (the hand stands when its turn comes).
pub async fn blackjack_leave(
    State(_state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let ctl = SALLE
        .get(table_id(&id, path)?)
        .ok_or_else(|| no_table(path))?;
    let mut st = ctl.state.lock().await;
    let seat = st.person_seat(user_id).ok_or_else(|| no_table(path))?;
    let in_play = st.seats[seat]
        .as_ref()
        .is_some_and(|s| s.play.as_ref().is_some_and(|p| p.bet > 0))
        && st.phase != Phase::Betting;
    if in_play {
        if let Some(Sitter::Person { leaving, .. }) = st.seats[seat].as_mut().map(|s| &mut s.sitter)
        {
            *leaving = true;
        }
    } else if st.seats[seat].as_ref().is_some_and(|s| s.play.is_none()) {
        st.seats[seat] = None;
    } else if let Some(Sitter::Person { leaving, .. }) =
        st.seats[seat].as_mut().map(|s| &mut s.sitter)
    {
        // A bet placed, the round not dealt yet: it is played out.
        *leaving = true;
    }
    st.changed(&ctl.version);
    Ok(ok(json!({"left": true})))
}
