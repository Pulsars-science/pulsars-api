//! `/v1/casino`: roulette and blackjack with brains (`docs/contract/casino.md`).
//!
//! Signed-in players only (a game token whose `sub` is an account). Every
//! stake is debited and every winning credited in the brains ledger, in
//! the transaction that draws the result, with `raison = 'casino'` and keys
//! `roulette:<id>:mise|gain`, `blackjack:<id>:mise|double|gain`. A stake
//! larger than the balance is refused (409 `insufficient_brains`).

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::site::ok;
use crate::auth::{self, AuthUser};
use crate::casino::blackjack::{self, Action, Hand, Outcome};
use crate::casino::random_below;
use crate::casino::roulette::{self, Bet};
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

// --- Blackjack --------------------------------------------------------------

#[derive(Debug, Serialize)]
struct CardView {
    rank: &'static str,
    suit: &'static str,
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
struct Side {
    cards: Vec<CardView>,
    /// The total of the visible cards.
    total: u32,
    soft: bool,
    /// Cards dealt face down: the dealer's second while the hand is in play.
    hidden: usize,
}

#[derive(Debug, Serialize)]
struct HandView {
    id: String,
    /// The table it is played at (`blackjack::TABLES`).
    table: String,
    bet: i64,
    /// The bet, twice it once doubled.
    stake: i64,
    doubled: bool,
    player: Side,
    dealer: Side,
    /// `playing` or `ended`.
    status: &'static str,
    outcome: Option<Outcome>,
    /// What the hand gave back (stake included), once ended.
    payout: Option<i64>,
    actions: Vec<Action>,
}

fn view(id: Uuid, table: &str, bet: i64, hand: &Hand) -> HandView {
    let ended = hand.outcome.is_some();
    let (player_total, player_soft) = blackjack::total(&hand.player);
    let shown: &[blackjack::Card] = if ended {
        &hand.dealer
    } else {
        &hand.dealer[..1.min(hand.dealer.len())]
    };
    let (dealer_total, dealer_soft) = blackjack::total(shown);
    HandView {
        id: id.to_string(),
        table: table.to_owned(),
        bet,
        stake: hand.stake(bet),
        doubled: hand.doubled,
        player: Side {
            cards: cards(&hand.player),
            total: player_total,
            soft: player_soft,
            hidden: 0,
        },
        dealer: Side {
            cards: cards(shown),
            total: dealer_total,
            soft: dealer_soft,
            hidden: hand.dealer.len() - shown.len(),
        },
        status: if ended { "ended" } else { "playing" },
        outcome: hand.outcome,
        payout: ended.then(|| hand.payout(bet)),
        actions: hand.actions(),
    }
}

#[derive(Debug, Serialize)]
struct Seat {
    /// The hand in play, `null` when none.
    hand: Option<HandView>,
    balance: i64,
}

/// `GET /v1/casino/blackjack` adds the tables to choose from.
#[derive(Debug, Serialize)]
struct Lobby {
    tables: &'static [blackjack::Table],
    hand: Option<HandView>,
    balance: i64,
}

#[derive(sqlx::FromRow)]
struct HandRow {
    id: Uuid,
    table_slug: String,
    bet: i32,
    state: sqlx::types::Json<Hand>,
}

async fn in_play(
    conn: &mut PgConnection,
    user_id: i64,
    lock: bool,
) -> Result<Option<HandRow>, sqlx::Error> {
    let sql = if lock {
        "SELECT id, table_slug, bet, state FROM game.casino_blackjack
          WHERE user_id = $1 AND ended_at IS NULL FOR UPDATE"
    } else {
        "SELECT id, table_slug, bet, state FROM game.casino_blackjack
          WHERE user_id = $1 AND ended_at IS NULL"
    };
    sqlx::query_as(sql).bind(user_id).fetch_optional(conn).await
}

/// Saves `hand`, and settles it when it is over: the winning is credited.
async fn save(
    conn: &mut PgConnection,
    user_id: i64,
    id: Uuid,
    bet: i64,
    hand: &Hand,
) -> Result<(), ApiError> {
    let ended = hand.outcome.is_some();
    let payout = ended.then(|| hand.payout(bet));
    let payout_i32 = payout
        .map(i32::try_from)
        .transpose()
        .map_err(|_| ApiError::Internal("blackjack payout out of range".to_owned()))?;
    sqlx::query(
        "UPDATE game.casino_blackjack
            SET state = $2, outcome = $3, payout = $4,
                ended_at = CASE WHEN $3::text IS NULL THEN NULL ELSE now() END
          WHERE id = $1",
    )
    .bind(id)
    .bind(sqlx::types::Json(hand))
    .bind(hand.outcome.map(|o| match o {
        Outcome::Blackjack => "blackjack",
        Outcome::Win => "win",
        Outcome::Push => "push",
        Outcome::Lose => "lose",
        Outcome::Bust => "bust",
    }))
    .bind(payout_i32)
    .execute(&mut *conn)
    .await?;
    if let Some(payout) = payout {
        movement(
            conn,
            user_id,
            payout,
            &format!("blackjack:{id}:gain"),
            json!({"game": "blackjack", "hand": id.to_string(), "outcome": hand.outcome}),
        )
        .await?;
    }
    Ok(())
}

/// `GET /v1/casino/blackjack`: the tables, the hand in play if any, and
/// the balance.
pub async fn blackjack_table(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
) -> Result<Response, ApiError> {
    let user_id = player(&claims, uri.path())?;
    let mut conn = state.db.acquire().await?;
    let row = in_play(&mut conn, user_id, false).await?;
    let balance = i64::from(members::brains(&state.db, user_id).await?);
    Ok(ok(Lobby {
        tables: &blackjack::TABLES,
        hand: row.map(|r| view(r.id, &r.table_slug, i64::from(r.bet), &r.state.0)),
        balance,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DealBody {
    /// The table's slug (`blackjack::TABLES`).
    pub table: String,
    pub bet: i64,
}

/// `POST /v1/casino/blackjack`: a new hand at `table`, for `bet` brains,
/// within the table's limits.
pub async fn blackjack_deal(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<DealBody>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let table = blackjack::table(&body.table)
        .ok_or_else(|| field("table", "unknown", "There is no table with this name."))?;
    if body.bet < table.min_bet {
        return Err(field(
            "bet",
            "below_minimum",
            &format!("The minimum bet at this table is {}.", table.min_bet),
        ));
    }
    if table.max_bet.is_some_and(|max| body.bet > max) {
        return Err(field(
            "bet",
            "above_maximum",
            "This bet is over the table's maximum.",
        ));
    }
    // A double makes it twice the bet, and a natural pays 2.5 times that.
    if body.bet > MAX_STAKE / 2 {
        return Err(field("bet", "too_large", "This bet is too large."));
    }
    let shoe = blackjack::shoe(table.decks).ok_or_else(random_failed)?;
    let hand = Hand::deal(shoe).ok_or_else(random_failed)?;
    let bet =
        i32::try_from(body.bet).map_err(|_| field("bet", "too_large", "This bet is too large."))?;

    let mut tx = state.db.begin().await?;
    let balance = brains::lock_balance(&mut tx, user_id)
        .await?
        .ok_or_else(|| gone(path))?;
    if in_play(&mut tx, user_id, true).await?.is_some() {
        return Err(ApiError::Conflict {
            reason: "hand_in_play",
            detail: "Finish the hand in play first.".to_owned(),
        });
    }
    if body.bet > balance {
        return Err(insufficient(balance, body.bet));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO game.casino_blackjack (id, user_id, table_slug, bet, state)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(user_id)
    .bind(table.slug)
    .bind(bet)
    .bind(sqlx::types::Json(&hand))
    .execute(&mut *tx)
    .await?;
    movement(
        &mut tx,
        user_id,
        -body.bet,
        &format!("blackjack:{id}:mise"),
        json!({"game": "blackjack", "hand": id.to_string()}),
    )
    .await?;
    // A natural on either side ends the hand at once.
    save(&mut tx, user_id, id, body.bet, &hand).await?;
    tx.commit().await?;

    let balance = balance - body.bet + hand.outcome.map_or(0, |_| hand.payout(body.bet));
    Ok(ok(Seat {
        hand: Some(view(id, table.slug, body.bet, &hand)),
        balance,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionBody {
    pub action: Action,
}

/// `POST /v1/casino/blackjack/{id}`: hit, stand or double on the hand in play.
pub async fn blackjack_action(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Json(body): Json<ActionBody>,
) -> Result<Response, ApiError> {
    let path = uri.path();
    let user_id = player(&claims, path)?;
    let not_found = || ApiError::NotFound {
        detail: "No hand in play with this id.".to_owned(),
        instance: Some(path.to_owned()),
    };
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;

    let mut tx = state.db.begin().await?;
    let mut balance = brains::lock_balance(&mut tx, user_id)
        .await?
        .ok_or_else(|| gone(path))?;
    let row = in_play(&mut tx, user_id, true)
        .await?
        .filter(|r| r.id == id)
        .ok_or_else(not_found)?;
    let bet = i64::from(row.bet);
    let table_slug = row.table_slug;
    let mut hand = row.state.0;

    if body.action == Action::Double {
        if !hand.actions().contains(&Action::Double) {
            return Err(field(
                "action",
                "not_allowed",
                "Doubling is only open on the first two cards.",
            ));
        }
        if bet > balance {
            return Err(insufficient(balance, bet));
        }
        movement(
            &mut tx,
            user_id,
            -bet,
            &format!("blackjack:{id}:double"),
            json!({"game": "blackjack", "hand": id.to_string()}),
        )
        .await?;
        balance -= bet;
    }
    if !hand.play(body.action) {
        return Err(field(
            "action",
            "not_allowed",
            "This action is not open now.",
        ));
    }
    save(&mut tx, user_id, id, bet, &hand).await?;
    tx.commit().await?;

    balance += hand.outcome.map_or(0, |_| hand.payout(bet));
    Ok(ok(Seat {
        hand: Some(view(id, &table_slug, bet, &hand)),
        balance,
    }))
}
