//! Writing decoded events to PostgreSQL.
//!
//! [`apply_tx`] stores one Solana transaction inside the caller's database
//! transaction, together with the cursor update and the change
//! notification. Either all of it is committed or none of it is.
//!
//! **Idempotency.** Each event is first inserted into `events` keyed by
//! `(signature, event_index)`. Derived tables (`orders`, `fills`, `candles`,
//! `book_updates`) are only updated when that insert created a new row, so
//! re-applying a transaction (after a crash between commit and cursor
//! read, or an overlapping backfill) changes nothing.
//!
//! **Order.** Events must be applied in ledger order: a fill updates the
//! maker order its placement created, and candle `close` is the last trade
//! applied. The ingest loop guarantees this (see [`crate::source`]).

use std::collections::BTreeSet;

use bigdecimal::num_bigint::BigInt;
use bigdecimal::{BigDecimal, Zero};
use chrono::{DateTime, Utc};
use ferrox_client::events::{
    cancel_reason, IndexedEvent, MarketInitialized, OrderPlaced, OrdersCancelled, RemovedOrder,
};
use sqlx::{PgConnection, PgPool};
use tracing::warn;

use crate::candles::Resolution;
use crate::decode::DecodedTx;
use crate::telemetry;

/// The Postgres channel the API listens on.
pub const NOTIFY_CHANNEL: &str = "ferrox_updates";

/// Storage failures.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// An on-chain value that cannot be represented (e.g. a timestamp
    /// outside chrono's range). Indicates corrupt input.
    #[error("unrepresentable value: {0}")]
    Value(String),
}

type Result<T, E = StoreError> = std::result::Result<T, E>;

fn n64(v: u64) -> BigDecimal {
    BigDecimal::from(v)
}

fn n128(v: u128) -> BigDecimal {
    BigDecimal::new(BigInt::from(v), 0)
}

fn slot_i64(slot: u64) -> Result<i64> {
    i64::try_from(slot).map_err(|_| StoreError::Value(format!("slot {slot}")))
}

fn time(unix: u64) -> Result<DateTime<Utc>> {
    i64::try_from(unix)
        .ok()
        .and_then(|s| DateTime::from_timestamp(s, 0))
        .ok_or_else(|| StoreError::Value(format!("timestamp {unix}")))
}

fn side_i16(side: u8) -> Result<i16> {
    match side {
        0 | 1 => Ok(i16::from(side)),
        _ => Err(StoreError::Value(format!("side {side}"))),
    }
}

/// Price (ticks) of an order id: the high 64 bits.
fn order_price(order_id: u128) -> u64 {
    // The shift leaves at most 64 significant bits, so this cannot fail.
    u64::try_from(order_id >> 64).unwrap_or(u64::MAX)
}

fn inconsistency(kind: &'static str, detail: &str) {
    metrics::counter!(telemetry::INCONSISTENCIES, "kind" => kind).increment(1);
    warn!(
        kind,
        detail, "event references state the indexer does not have"
    );
}

/// What [`apply_tx`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyStats {
    /// Events stored for the first time.
    pub new_events: usize,
    /// Events already stored (skipped).
    pub duplicate_events: usize,
}

/// Per-transaction context shared by the event handlers.
struct TxCtx<'a> {
    signature: &'a str,
    slot: i64,
    /// Price levels whose resting quantity changed: (market, side, price).
    touched: BTreeSet<(String, i16, u64)>,
    /// Markets with any change, for the notification.
    markets: BTreeSet<String>,
}

/// The cursor: the last transaction ingested, if any.
pub async fn load_cursor(pool: &PgPool, program_id: &str) -> Result<Option<(String, u64)>> {
    let row = sqlx::query!(
        "SELECT last_signature, last_slot FROM indexer_cursor WHERE program_id = $1",
        program_id
    )
    .fetch_optional(pool)
    .await?;
    row.map(|r| {
        let slot =
            u64::try_from(r.last_slot).map_err(|_| StoreError::Value("cursor slot".into()))?;
        Ok((r.last_signature, slot))
    })
    .transpose()
}

/// Moves the cursor to `signature`.
pub async fn advance_cursor(
    conn: &mut PgConnection,
    program_id: &str,
    signature: &str,
    slot: u64,
) -> Result<()> {
    sqlx::query!(
        r#"INSERT INTO indexer_cursor (program_id, last_signature, last_slot, updated_at)
           VALUES ($1, $2, $3, now())
           ON CONFLICT (program_id) DO UPDATE
           SET last_signature = EXCLUDED.last_signature,
               last_slot = EXCLUDED.last_slot,
               updated_at = now()"#,
        program_id,
        signature,
        slot_i64(slot)?
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores `tx`'s events, advances the cursor to it and queues a change
/// notification (delivered when the caller commits).
pub async fn apply_tx(
    conn: &mut PgConnection,
    program_id: &str,
    tx: &DecodedTx,
) -> Result<ApplyStats> {
    let mut ctx = TxCtx {
        signature: &tx.signature,
        slot: slot_i64(tx.slot)?,
        touched: BTreeSet::new(),
        markets: BTreeSet::new(),
    };
    let mut stats = ApplyStats::default();

    for (index, decoded) in tx.events.iter().enumerate() {
        let event_index =
            i32::try_from(index).map_err(|_| StoreError::Value("event index".into()))?;
        let (market, kind) = match &decoded.event {
            IndexedEvent::MarketInitialized(e) => (e.market, "market_initialized"),
            IndexedEvent::OrderPlaced(e) => (e.market, "order_placed"),
            IndexedEvent::OrdersCancelled(e) => (e.market, "orders_cancelled"),
        };
        let market = market.to_string();
        let inserted = sqlx::query!(
            r#"INSERT INTO events (signature, event_index, slot, market, kind, data)
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT (signature, event_index) DO NOTHING"#,
            ctx.signature,
            event_index,
            ctx.slot,
            market,
            kind,
            decoded.data.as_slice()
        )
        .execute(&mut *conn)
        .await?
        .rows_affected()
            == 1;
        if !inserted {
            stats.duplicate_events += 1;
            continue;
        }
        stats.new_events += 1;
        metrics::counter!(telemetry::EVENTS, "kind" => kind).increment(1);
        ctx.markets.insert(market);

        match &decoded.event {
            IndexedEvent::MarketInitialized(e) => market_initialized(conn, &ctx, e).await?,
            IndexedEvent::OrderPlaced(e) => order_placed(conn, &mut ctx, event_index, e).await?,
            IndexedEvent::OrdersCancelled(e) => orders_cancelled(conn, &mut ctx, e).await?,
        }
    }

    record_book_updates(conn, &ctx).await?;
    advance_cursor(conn, program_id, &tx.signature, tx.slot).await?;
    for market in &ctx.markets {
        let payload = serde_json::json!({ "market": market, "slot": tx.slot }).to_string();
        sqlx::query!("SELECT pg_notify($1, $2)", NOTIFY_CHANNEL, payload)
            .execute(&mut *conn)
            .await?;
    }
    Ok(stats)
}

async fn market_initialized(
    conn: &mut PgConnection,
    ctx: &TxCtx<'_>,
    e: &MarketInitialized,
) -> Result<()> {
    sqlx::query!(
        r#"INSERT INTO markets (
               address, authority, base_mint, quote_mint, bids, asks, event_queue,
               base_decimals, quote_decimals, base_lot_size, quote_tick_size,
               taker_fee_bps, maker_fee_bps, created_slot, created_signature, created_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
           ON CONFLICT (address) DO NOTHING"#,
        e.market.to_string(),
        e.authority.to_string(),
        e.base_mint.to_string(),
        e.quote_mint.to_string(),
        e.bids.to_string(),
        e.asks.to_string(),
        e.event_queue.to_string(),
        i16::from(e.base_decimals),
        i16::from(e.quote_decimals),
        n64(e.base_lot_size),
        n64(e.quote_tick_size),
        i32::from(e.taker_fee_bps),
        i32::from(e.maker_fee_bps),
        ctx.slot,
        ctx.signature,
        time(e.timestamp)?
    )
    .execute(conn)
    .await?;
    Ok(())
}

async fn order_placed(
    conn: &mut PgConnection,
    ctx: &mut TxCtx<'_>,
    event_index: i32,
    e: &OrderPlaced,
) -> Result<()> {
    let market = e.market.to_string();
    let Some(tick) = sqlx::query_scalar!(
        "SELECT quote_tick_size FROM markets WHERE address = $1",
        market
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        inconsistency("unknown_market", &market);
        return Ok(());
    };
    let ts = time(e.timestamp)?;
    let side = side_i16(e.side)?;
    let maker_side = 1 - side;
    let taker_owner = e.owner.to_string();
    let taker_oo = e.open_orders.to_string();

    for (fill_index, f) in e.fills.iter().enumerate() {
        let fill_index =
            i32::try_from(fill_index).map_err(|_| StoreError::Value("fill index".into()))?;
        let maker = sqlx::query!(
            r#"UPDATE orders
               SET filled_lots = filled_lots + $3,
                   remaining_lots = remaining_lots - $3,
                   status = CASE WHEN remaining_lots - $3 = 0 THEN 'filled' ELSE status END,
                   updated_slot = $4,
                   updated_at = $5
               WHERE market = $1 AND order_id = $2 AND status = 'open' AND remaining_lots >= $3
               RETURNING owner, remaining_lots"#,
            market,
            n128(f.maker_order_id),
            n64(f.quantity),
            ctx.slot,
            ts
        )
        .fetch_optional(&mut *conn)
        .await?;
        let maker_owner = match maker {
            Some(m) => {
                if m.remaining_lots.is_zero() != f.maker_out {
                    inconsistency(
                        "maker_out_mismatch",
                        &format!("{market} order {}", f.maker_order_id),
                    );
                }
                Some(m.owner)
            }
            None => {
                inconsistency(
                    "unknown_maker_order",
                    &format!("{market} order {}", f.maker_order_id),
                );
                None
            }
        };

        let notional = n64(f.price) * n64(f.quantity) * &tick;
        let inserted = sqlx::query!(
            r#"INSERT INTO fills (
                   market, seq_num, signature, event_index, fill_index, slot, ts,
                   taker_side, taker_open_orders, taker_owner, taker_client_order_id,
                   maker_open_orders, maker_owner, maker_order_id, maker_client_order_id,
                   price, quantity, quote_notional, maker_out)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)
               ON CONFLICT (market, seq_num) DO NOTHING"#,
            market,
            n64(f.seq_num),
            ctx.signature,
            event_index,
            fill_index,
            ctx.slot,
            ts,
            side,
            taker_oo,
            taker_owner,
            n64(e.client_order_id),
            f.maker.to_string(),
            maker_owner,
            n128(f.maker_order_id),
            n64(f.maker_client_order_id),
            n64(f.price),
            n64(f.quantity),
            notional,
            f.maker_out
        )
        .execute(&mut *conn)
        .await?
        .rows_affected()
            == 1;
        if inserted {
            update_candles(conn, &market, ts, f.price, f.quantity, &notional).await?;
        }
        ctx.touched.insert((market.clone(), maker_side, f.price));
    }

    for r in &e.removed {
        remove_order(conn, ctx, &market, r, ts).await?;
    }

    // The placement itself.
    let (status, close_reason) = if e.posted_base_lots > 0 {
        ("open", None)
    } else if e.base_lots_filled == e.max_base_lots {
        ("filled", None)
    } else {
        ("closed", Some("expired"))
    };
    sqlx::query!(
        r#"INSERT INTO orders (
               market, signature, event_index, order_id, open_orders, owner, side, order_type,
               limit_price, client_order_id, original_lots, filled_lots, remaining_lots,
               status, close_reason, placed_slot, placed_at, updated_slot, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $16, $17)
           ON CONFLICT (signature, event_index) DO NOTHING"#,
        market,
        ctx.signature,
        event_index,
        e.posted_order_id.map(n128),
        taker_oo,
        taker_owner,
        side,
        i16::from(e.order_type),
        n64(e.limit_price),
        n64(e.client_order_id),
        n64(e.max_base_lots),
        n64(e.base_lots_filled),
        n64(e.posted_base_lots),
        status,
        close_reason,
        ctx.slot,
        ts
    )
    .execute(&mut *conn)
    .await?;
    if e.posted_base_lots > 0 {
        ctx.touched.insert((market, side, e.limit_price));
    }
    Ok(())
}

async fn orders_cancelled(
    conn: &mut PgConnection,
    ctx: &mut TxCtx<'_>,
    e: &OrdersCancelled,
) -> Result<()> {
    let market = e.market.to_string();
    let ts = time(e.timestamp)?;
    for r in &e.orders {
        remove_order(conn, ctx, &market, r, ts).await?;
    }
    Ok(())
}

async fn remove_order(
    conn: &mut PgConnection,
    ctx: &mut TxCtx<'_>,
    market: &str,
    r: &RemovedOrder,
    ts: DateTime<Utc>,
) -> Result<()> {
    let reason = match r.reason {
        cancel_reason::OWNER => "owner",
        cancel_reason::SELF_TRADE => "self_trade",
        cancel_reason::EVICTED => "evicted",
        other => return Err(StoreError::Value(format!("cancel reason {other}"))),
    };
    let updated = sqlx::query!(
        r#"UPDATE orders
           SET remaining_lots = 0, status = 'cancelled', close_reason = $3,
               updated_slot = $4, updated_at = $5
           WHERE market = $1 AND order_id = $2 AND status = 'open'"#,
        market,
        n128(r.order_id),
        reason,
        ctx.slot,
        ts
    )
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if updated == 0 {
        inconsistency(
            "unknown_removed_order",
            &format!("{market} order {}", r.order_id),
        );
    }
    ctx.touched.insert((
        market.to_string(),
        side_i16(r.side)?,
        order_price(r.order_id),
    ));
    Ok(())
}

async fn update_candles(
    conn: &mut PgConnection,
    market: &str,
    ts: DateTime<Utc>,
    price: u64,
    quantity: u64,
    notional: &BigDecimal,
) -> Result<()> {
    for resolution in Resolution::ALL {
        // Rows are applied in ledger order, so the latest trade is the close.
        sqlx::query!(
            r#"INSERT INTO candles (market, resolution, bucket, open, high, low, close,
                                    base_lots, quote_notional, trades)
               VALUES ($1, $2, $3, $4, $4, $4, $4, $5, $6, 1)
               ON CONFLICT (market, resolution, bucket) DO UPDATE
               SET high = GREATEST(candles.high, EXCLUDED.high),
                   low = LEAST(candles.low, EXCLUDED.low),
                   close = EXCLUDED.close,
                   base_lots = candles.base_lots + EXCLUDED.base_lots,
                   quote_notional = candles.quote_notional + EXCLUDED.quote_notional,
                   trades = candles.trades + 1"#,
            market,
            resolution.label(),
            resolution.bucket(ts),
            n64(price),
            n64(quantity),
            notional
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Records the new total resting at every price level this transaction
/// touched.
async fn record_book_updates(conn: &mut PgConnection, ctx: &TxCtx<'_>) -> Result<()> {
    for (market, side, price) in &ctx.touched {
        sqlx::query!(
            r#"INSERT INTO book_updates (market, slot, signature, side, price, quantity)
               SELECT $1, $2, $3, $4, $5, COALESCE(SUM(remaining_lots), 0)
               FROM orders
               WHERE market = $1 AND side = $4 AND limit_price = $5 AND status = 'open'"#,
            market,
            ctx.slot,
            ctx.signature,
            side,
            n64(*price)
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Deletes book updates older than `hours`.
pub async fn prune_book_updates(pool: &PgPool, hours: i32) -> Result<u64> {
    Ok(sqlx::query!(
        "DELETE FROM book_updates WHERE created_at < now() - make_interval(hours => $1)",
        hours
    )
    .execute(pool)
    .await?
    .rows_affected())
}
