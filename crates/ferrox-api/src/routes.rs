//! REST handlers and their OpenAPI descriptions.
//!
//! Conventions:
//! - Prices and sizes come as human-readable decimal strings, with the exact
//!   on-chain integers alongside (`*_ticks`, `*lots`), also as strings.
//! - List endpoints use keyset pagination: pass the returned `next_cursor`
//!   as `before` to get the next (older) page. A `null` cursor means the end.

use axum::extract::State;
use axum::Json;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::error::{ApiError, ErrorBody};
use crate::extract::{address, bounded, ApiPath, ApiQuery};
use crate::feed::taker_side;
use crate::format::{int, Units};
use crate::state::AppState;

/// OpenAPI document root.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ferrox API",
        description = "Market data for the Ferrox on-chain order book (devnet/localnet only).",
        license(name = "Apache-2.0")
    ),
    tags((name = "markets"), (name = "users")),
    components(schemas(ErrorBody))
)]
pub struct ApiDoc;

type ApiResult<T> = Result<Json<T>, ApiError>;

async fn units_or_404(state: &AppState, market: &str) -> Result<std::sync::Arc<Units>, ApiError> {
    state
        .markets
        .units(&state.pool, market)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("market {market} not found")))
}

// ---------------------------------------------------------------- markets

/// A market.
#[derive(Debug, Serialize, ToSchema)]
pub struct Market {
    /// Market address.
    pub address: String,
    /// Fee collector.
    pub authority: String,
    /// Base mint.
    pub base_mint: String,
    /// Quote mint.
    pub quote_mint: String,
    /// Bids account.
    pub bids: String,
    /// Asks account.
    pub asks: String,
    /// Event queue account.
    pub event_queue: String,
    /// Base mint decimals.
    pub base_decimals: i16,
    /// Quote mint decimals.
    pub quote_decimals: i16,
    /// Base atoms per lot.
    pub base_lot_size: String,
    /// Quote atoms per lot per tick.
    pub quote_tick_size: String,
    /// Minimum order size (base): one lot.
    pub min_size: String,
    /// Price increment (quote per base): one tick.
    pub tick_price: String,
    /// Taker fee (basis points).
    pub taker_fee_bps: i32,
    /// Maker fee (basis points).
    pub maker_fee_bps: i32,
    /// Slot the market was created in.
    pub created_slot: i64,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

/// A page of markets.
#[derive(Debug, Serialize, ToSchema)]
pub struct MarketPage {
    /// Markets, ordered by address.
    pub data: Vec<Market>,
    /// Pass as `after` for the next page; `null` at the end.
    pub next_cursor: Option<String>,
}

/// Market list query.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MarketsQuery {
    /// Page size (1–100, default 50).
    pub limit: Option<u32>,
    /// Return markets with addresses after this one.
    pub after: Option<String>,
}

struct MarketRow {
    address: String,
    authority: String,
    base_mint: String,
    quote_mint: String,
    bids: String,
    asks: String,
    event_queue: String,
    base_decimals: i16,
    quote_decimals: i16,
    base_lot_size: BigDecimal,
    quote_tick_size: BigDecimal,
    taker_fee_bps: i32,
    maker_fee_bps: i32,
    created_slot: i64,
    created_at: DateTime<Utc>,
}

impl From<MarketRow> for Market {
    fn from(r: MarketRow) -> Self {
        let units = Units {
            base_lot_size: r.base_lot_size.clone(),
            quote_tick_size: r.quote_tick_size.clone(),
            base_decimals: u32::try_from(r.base_decimals).unwrap_or(0),
            quote_decimals: u32::try_from(r.quote_decimals).unwrap_or(0),
        };
        let one = BigDecimal::from(1);
        Self {
            min_size: units.size(&one),
            tick_price: units.price(&one),
            address: r.address,
            authority: r.authority,
            base_mint: r.base_mint,
            quote_mint: r.quote_mint,
            bids: r.bids,
            asks: r.asks,
            event_queue: r.event_queue,
            base_decimals: r.base_decimals,
            quote_decimals: r.quote_decimals,
            base_lot_size: int(&r.base_lot_size),
            quote_tick_size: int(&r.quote_tick_size),
            taker_fee_bps: r.taker_fee_bps,
            maker_fee_bps: r.maker_fee_bps,
            created_slot: r.created_slot,
            created_at: r.created_at,
        }
    }
}

/// List markets.
#[utoipa::path(
    get, path = "/markets", tag = "markets",
    params(MarketsQuery),
    responses(
        (status = 200, body = MarketPage),
        (status = 400, body = ErrorBody),
    )
)]
pub async fn list_markets(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<MarketsQuery>,
) -> ApiResult<MarketPage> {
    let limit = bounded(q.limit.unwrap_or(50), 1, 100, "limit")?;
    let after = q
        .after
        .as_deref()
        .map(|a| address(a, "after"))
        .transpose()?;
    let rows = sqlx::query_as!(
        MarketRow,
        r#"SELECT address, authority, base_mint, quote_mint, bids, asks, event_queue,
                  base_decimals, quote_decimals, base_lot_size, quote_tick_size,
                  taker_fee_bps, maker_fee_bps, created_slot, created_at
           FROM markets WHERE ($1::text IS NULL OR address > $1)
           ORDER BY address LIMIT $2"#,
        after,
        limit
    )
    .fetch_all(&state.pool)
    .await?;
    let next_cursor = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|r| r.address.clone()))
        .flatten();
    Ok(Json(MarketPage {
        data: rows.into_iter().map(Market::from).collect(),
        next_cursor,
    }))
}

/// Get one market.
#[utoipa::path(
    get, path = "/markets/{id}", tag = "markets",
    params(("id" = String, Path, description = "Market address")),
    responses(
        (status = 200, body = Market),
        (status = 400, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
pub async fn get_market(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> ApiResult<Market> {
    let id = address(&id, "market id")?;
    let row = sqlx::query_as!(
        MarketRow,
        r#"SELECT address, authority, base_mint, quote_mint, bids, asks, event_queue,
                  base_decimals, quote_decimals, base_lot_size, quote_tick_size,
                  taker_fee_bps, maker_fee_bps, created_slot, created_at
           FROM markets WHERE address = $1"#,
        id
    )
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("market {id} not found")))?;
    Ok(Json(row.into()))
}

// -------------------------------------------------------------- orderbook

/// One aggregated price level.
#[derive(Debug, Serialize, ToSchema)]
pub struct Level {
    /// Price (quote per base).
    pub price: String,
    /// Price in ticks.
    pub price_ticks: String,
    /// Total size (base).
    pub size: String,
    /// Total size in lots.
    pub lots: String,
    /// Number of orders at this level.
    pub orders: i64,
}

/// An aggregated order book snapshot.
#[derive(Debug, Serialize, ToSchema)]
pub struct OrderBook {
    /// Market address.
    pub market: String,
    /// Book sequence number at the snapshot. WebSocket `book_delta`
    /// messages with a greater `seq` apply on top of it.
    pub seq: i64,
    /// Bids, best (highest) first.
    pub bids: Vec<Level>,
    /// Asks, best (lowest) first.
    pub asks: Vec<Level>,
}

/// Order book query.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BookQuery {
    /// Levels per side (1–500, default 50).
    pub depth: Option<u32>,
}

/// Builds a snapshot inside one repeatable-read transaction, so the levels
/// and `seq` describe the same moment.
pub async fn book_snapshot(
    state: &AppState,
    market: &str,
    depth: i64,
) -> Result<OrderBook, ApiError> {
    let units = units_or_404(state, market).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let seq = sqlx::query_scalar!(
        r#"SELECT COALESCE(MAX(id), 0) AS "seq!" FROM book_updates WHERE market = $1"#,
        market
    )
    .fetch_one(&mut *tx)
    .await?;
    let bids = sqlx::query!(
        r#"SELECT limit_price AS "price!", SUM(remaining_lots) AS "lots!", COUNT(*) AS "orders!"
           FROM orders WHERE market = $1 AND side = 0 AND status = 'open'
           GROUP BY limit_price ORDER BY limit_price DESC LIMIT $2"#,
        market,
        depth
    )
    .fetch_all(&mut *tx)
    .await?;
    let asks = sqlx::query!(
        r#"SELECT limit_price AS "price!", SUM(remaining_lots) AS "lots!", COUNT(*) AS "orders!"
           FROM orders WHERE market = $1 AND side = 1 AND status = 'open'
           GROUP BY limit_price ORDER BY limit_price ASC LIMIT $2"#,
        market,
        depth
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let level = |price: &BigDecimal, lots: &BigDecimal, orders: i64| Level {
        price: units.price(price),
        price_ticks: int(price),
        size: units.size(lots),
        lots: int(lots),
        orders,
    };
    Ok(OrderBook {
        market: market.to_string(),
        seq,
        bids: bids
            .iter()
            .map(|l| level(&l.price, &l.lots, l.orders))
            .collect(),
        asks: asks
            .iter()
            .map(|l| level(&l.price, &l.lots, l.orders))
            .collect(),
    })
}

/// Aggregated order book.
#[utoipa::path(
    get, path = "/markets/{id}/orderbook", tag = "markets",
    params(("id" = String, Path, description = "Market address"), BookQuery),
    responses(
        (status = 200, body = OrderBook),
        (status = 400, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
pub async fn orderbook(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<BookQuery>,
) -> ApiResult<OrderBook> {
    let id = address(&id, "market id")?;
    let depth = bounded(q.depth.unwrap_or(50), 1, 500, "depth")?;
    Ok(Json(book_snapshot(&state, &id, depth).await?))
}

// ----------------------------------------------------------------- trades

/// A trade (fill).
#[derive(Debug, Serialize, ToSchema)]
pub struct Trade {
    /// Fill id (pagination cursor).
    pub id: i64,
    /// Event-queue sequence number.
    pub seq_num: String,
    /// Transaction signature.
    pub signature: String,
    /// Slot.
    pub slot: i64,
    /// Execution time.
    pub time: DateTime<Utc>,
    /// Taker side: `buy` or `sell`.
    pub side: String,
    /// Price (quote per base).
    pub price: String,
    /// Price in ticks.
    pub price_ticks: String,
    /// Size (base).
    pub size: String,
    /// Size in lots.
    pub lots: String,
    /// Quote amount exchanged.
    pub quote_amount: String,
    /// Taker wallet.
    pub taker: String,
    /// Maker wallet (`null` if the maker order predates indexed history).
    pub maker: Option<String>,
}

/// A page of trades.
#[derive(Debug, Serialize, ToSchema)]
pub struct TradePage {
    /// Trades, newest first.
    pub data: Vec<Trade>,
    /// Pass as `before` for older trades; `null` at the end.
    pub next_cursor: Option<i64>,
}

/// Trades query.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TradesQuery {
    /// Page size (1–1000, default 100).
    pub limit: Option<u32>,
    /// Return trades older than this id.
    pub before: Option<i64>,
}

/// Recent trades.
#[utoipa::path(
    get, path = "/markets/{id}/trades", tag = "markets",
    params(("id" = String, Path, description = "Market address"), TradesQuery),
    responses(
        (status = 200, body = TradePage),
        (status = 400, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
pub async fn trades(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<TradesQuery>,
) -> ApiResult<TradePage> {
    let id = address(&id, "market id")?;
    let limit = bounded(q.limit.unwrap_or(100), 1, 1000, "limit")?;
    let units = units_or_404(&state, &id).await?;
    let rows = sqlx::query!(
        r#"SELECT id, seq_num, signature, slot, ts, taker_side, taker_owner, maker_owner,
                  price, quantity, quote_notional
           FROM fills WHERE market = $1 AND ($2::bigint IS NULL OR id < $2)
           ORDER BY id DESC LIMIT $3"#,
        id,
        q.before,
        limit
    )
    .fetch_all(&state.pool)
    .await?;
    let next_cursor = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    let data = rows
        .into_iter()
        .map(|r| Trade {
            id: r.id,
            seq_num: int(&r.seq_num),
            signature: r.signature,
            slot: r.slot,
            time: r.ts,
            side: taker_side(r.taker_side).to_string(),
            price: units.price(&r.price),
            price_ticks: int(&r.price),
            size: units.size(&r.quantity),
            lots: int(&r.quantity),
            quote_amount: units.quote(&r.quote_notional),
            taker: r.taker_owner,
            maker: r.maker_owner,
        })
        .collect();
    Ok(Json(TradePage { data, next_cursor }))
}

// ---------------------------------------------------------------- candles

/// One OHLCV candle.
#[derive(Debug, Serialize, ToSchema)]
pub struct Candle {
    /// Bucket start.
    pub time: DateTime<Utc>,
    /// First trade price.
    pub open: String,
    /// Highest price.
    pub high: String,
    /// Lowest price.
    pub low: String,
    /// Last trade price.
    pub close: String,
    /// Base volume.
    pub base_volume: String,
    /// Quote volume.
    pub quote_volume: String,
    /// Number of trades.
    pub trades: i64,
}

/// Candles query.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CandlesQuery {
    /// `1m`, `5m` or `1h` (default `1m`).
    pub resolution: Option<String>,
    /// Range start, Unix seconds (inclusive). Default: `to − limit × resolution`.
    pub from: Option<i64>,
    /// Range end, Unix seconds (exclusive). Default: now.
    pub to: Option<i64>,
    /// Maximum candles (1–1000, default 500).
    pub limit: Option<u32>,
}

/// OHLCV candles, oldest first. Buckets without trades are omitted.
#[utoipa::path(
    get, path = "/markets/{id}/candles", tag = "markets",
    params(("id" = String, Path, description = "Market address"), CandlesQuery),
    responses(
        (status = 200, body = Vec<Candle>),
        (status = 400, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
pub async fn candles(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<CandlesQuery>,
) -> ApiResult<Vec<Candle>> {
    let id = address(&id, "market id")?;
    let resolution = q.resolution.as_deref().unwrap_or("1m");
    let seconds = match resolution {
        "1m" => 60,
        "5m" => 300,
        "1h" => 3600,
        _ => return Err(ApiError::bad_request("resolution must be 1m, 5m or 1h")),
    };
    let limit = bounded(q.limit.unwrap_or(500), 1, 1000, "limit")?;
    let to = q.to.unwrap_or_else(|| Utc::now().timestamp());
    let from = q.from.unwrap_or(to - limit * seconds);
    if from >= to {
        return Err(ApiError::bad_request("from must be before to"));
    }
    let to_time = |secs: i64, what: &str| {
        DateTime::from_timestamp(secs, 0)
            .ok_or_else(|| ApiError::bad_request(format!("{what} is out of range")))
    };
    let (from, to) = (to_time(from, "from")?, to_time(to, "to")?);
    let units = units_or_404(&state, &id).await?;
    let rows = sqlx::query!(
        r#"SELECT bucket, open, high, low, close, base_lots, quote_notional, trades
           FROM candles
           WHERE market = $1 AND resolution = $2 AND bucket >= $3 AND bucket < $4
           ORDER BY bucket ASC LIMIT $5"#,
        id,
        resolution,
        from,
        to,
        limit
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Candle {
                time: r.bucket,
                open: units.price(&r.open),
                high: units.price(&r.high),
                low: units.price(&r.low),
                close: units.price(&r.close),
                base_volume: units.size(&r.base_lots),
                quote_volume: units.quote(&r.quote_notional),
                trades: r.trades,
            })
            .collect(),
    ))
}

// ------------------------------------------------------------------ users

/// An order placement.
#[derive(Debug, Serialize, ToSchema)]
pub struct Order {
    /// Row id (pagination cursor).
    pub id: i64,
    /// Market address.
    pub market: String,
    /// On-chain order id (`null` if no part rested on the book).
    pub order_id: Option<String>,
    /// Client order id.
    pub client_order_id: String,
    /// `buy` or `sell`.
    pub side: String,
    /// `limit`, `post_only`, `immediate_or_cancel` or `fill_or_kill`.
    pub order_type: String,
    /// Limit price (quote per base).
    pub price: String,
    /// Limit price in ticks.
    pub price_ticks: String,
    /// Requested size (base).
    pub size: String,
    /// Filled size (base).
    pub filled: String,
    /// Size still resting (base).
    pub remaining: String,
    /// `open`, `filled`, `cancelled` or `closed`.
    pub status: String,
    /// For `cancelled`: `owner`, `self_trade` or `evicted`. For `closed`:
    /// `expired`.
    pub close_reason: Option<String>,
    /// Placement transaction.
    pub signature: String,
    /// Placement slot.
    pub placed_slot: i64,
    /// Placement time.
    pub placed_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// A page of orders.
#[derive(Debug, Serialize, ToSchema)]
pub struct OrderPage {
    /// Orders, newest first.
    pub data: Vec<Order>,
    /// Pass as `before` for older orders; `null` at the end.
    pub next_cursor: Option<i64>,
}

/// User orders query.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UserOrdersQuery {
    /// Only this market.
    pub market: Option<String>,
    /// Only this status: `open`, `filled`, `cancelled` or `closed`.
    pub status: Option<String>,
    /// Page size (1–500, default 100).
    pub limit: Option<u32>,
    /// Return orders older than this id.
    pub before: Option<i64>,
}

fn order_type(t: i16) -> &'static str {
    match t {
        0 => "limit",
        1 => "post_only",
        2 => "immediate_or_cancel",
        _ => "fill_or_kill",
    }
}

/// A wallet's orders.
#[utoipa::path(
    get, path = "/users/{pubkey}/orders", tag = "users",
    params(("pubkey" = String, Path, description = "Wallet address"), UserOrdersQuery),
    responses(
        (status = 200, body = OrderPage),
        (status = 400, body = ErrorBody),
    )
)]
pub async fn user_orders(
    State(state): State<AppState>,
    ApiPath(pubkey): ApiPath<String>,
    ApiQuery(q): ApiQuery<UserOrdersQuery>,
) -> ApiResult<OrderPage> {
    let owner = address(&pubkey, "pubkey")?;
    let market = q
        .market
        .as_deref()
        .map(|m| address(m, "market"))
        .transpose()?;
    if let Some(s) = q.status.as_deref() {
        if !matches!(s, "open" | "filled" | "cancelled" | "closed") {
            return Err(ApiError::bad_request(
                "status must be open, filled, cancelled or closed",
            ));
        }
    }
    let limit = bounded(q.limit.unwrap_or(100), 1, 500, "limit")?;
    let rows = sqlx::query!(
        r#"SELECT id, market, order_id, client_order_id, side, order_type, limit_price,
                  original_lots, filled_lots, remaining_lots, status, close_reason,
                  signature, placed_slot, placed_at, updated_at
           FROM orders
           WHERE owner = $1
             AND ($2::text IS NULL OR market = $2)
             AND ($3::text IS NULL OR status = $3)
             AND ($4::bigint IS NULL OR id < $4)
           ORDER BY id DESC LIMIT $5"#,
        owner,
        market,
        q.status,
        q.before,
        limit
    )
    .fetch_all(&state.pool)
    .await?;
    let next_cursor = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    let mut data = Vec::with_capacity(rows.len());
    for r in rows {
        let units = units_or_404(&state, &r.market).await?;
        data.push(Order {
            id: r.id,
            order_id: r.order_id.as_ref().map(int),
            client_order_id: int(&r.client_order_id),
            side: taker_side(r.side).to_string(),
            order_type: order_type(r.order_type).to_string(),
            price: units.price(&r.limit_price),
            price_ticks: int(&r.limit_price),
            size: units.size(&r.original_lots),
            filled: units.size(&r.filled_lots),
            remaining: units.size(&r.remaining_lots),
            status: r.status,
            close_reason: r.close_reason,
            signature: r.signature,
            placed_slot: r.placed_slot,
            placed_at: r.placed_at,
            updated_at: r.updated_at,
            market: r.market,
        });
    }
    Ok(Json(OrderPage { data, next_cursor }))
}
