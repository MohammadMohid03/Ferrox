//! Database tests for the indexer: event application, idempotency, candles,
//! book updates and backfill through `run_pass` with a scripted chain.
//!
//! Each test gets a fresh database from `#[sqlx::test]` (needs
//! `DATABASE_URL` pointing at a server where the user may create databases).

use std::collections::HashMap;
use std::sync::Mutex;

use anchor_lang::prelude::Pubkey;
use anchor_lang::Event;
use bigdecimal::BigDecimal;
use ferrox_client::events::IndexedEvent;
use ferrox_clob::events::{
    cancel_reason, FillRecord, MarketInitialized, OrderPlaced, OrdersCancelled, RemovedOrder,
};
use ferrox_indexer::decode::{DecodedEvent, DecodedTx, RawInner, RawTx};
use ferrox_indexer::ingest::{run_pass, IngestConfig, Progress};
use ferrox_indexer::source::{AccountsAt, ChainSource, SigInfo, SourceError};
use ferrox_indexer::store::{apply_tx, load_cursor};
use sqlx::PgPool;

const PROGRAM: &str = "859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5";
/// 2023-11-14T22:13:20Z: a minute boundary plus 20 s.
const T0: u64 = 1_700_000_000;
const BID: u8 = 0;
const ASK: u8 = 1;

struct Fixture {
    market: Pubkey,
    maker: Pubkey,
    maker_oo: Pubkey,
    taker: Pubkey,
    taker_oo: Pubkey,
}

impl Fixture {
    fn new() -> Self {
        Self {
            market: Pubkey::new_unique(),
            maker: Pubkey::new_unique(),
            maker_oo: Pubkey::new_unique(),
            taker: Pubkey::new_unique(),
            taker_oo: Pubkey::new_unique(),
        }
    }

    fn init(&self) -> IndexedEvent {
        IndexedEvent::MarketInitialized(MarketInitialized {
            market: self.market,
            authority: Pubkey::new_unique(),
            base_mint: Pubkey::new_unique(),
            quote_mint: Pubkey::new_unique(),
            bids: Pubkey::new_unique(),
            asks: Pubkey::new_unique(),
            event_queue: Pubkey::new_unique(),
            base_decimals: 9,
            quote_decimals: 6,
            base_lot_size: 1_000_000,
            quote_tick_size: 1,
            taker_fee_bps: 10,
            maker_fee_bps: 0,
            timestamp: T0,
        })
    }

    /// A resting ask by the maker.
    fn ask(&self, price: u64, lots: u64, seq: u64) -> IndexedEvent {
        IndexedEvent::OrderPlaced(OrderPlaced {
            market: self.market,
            open_orders: self.maker_oo,
            owner: self.maker,
            side: ASK,
            order_type: 0,
            limit_price: price,
            max_base_lots: lots,
            client_order_id: seq,
            base_lots_filled: 0,
            quote_notional: 0,
            taker_fee: 0,
            posted_order_id: Some(order_id(price, seq)),
            posted_base_lots: lots,
            expired_base_lots: 0,
            timestamp: T0,
            fills: vec![],
            removed: vec![],
        })
    }

    /// The taker's IOC buy filling `fills` (price, lots, maker seq, maker out).
    fn take(
        &self,
        limit: u64,
        max: u64,
        fills: &[(u64, u64, u64, bool)],
        first_seq: u64,
        ts: u64,
    ) -> IndexedEvent {
        let filled: u64 = fills.iter().map(|f| f.1).sum();
        IndexedEvent::OrderPlaced(OrderPlaced {
            market: self.market,
            open_orders: self.taker_oo,
            owner: self.taker,
            side: BID,
            order_type: 2,
            limit_price: limit,
            max_base_lots: max,
            client_order_id: 99,
            base_lots_filled: filled,
            quote_notional: fills.iter().map(|f| f.0 * f.1).sum(),
            taker_fee: 0,
            posted_order_id: None,
            posted_base_lots: 0,
            expired_base_lots: max - filled,
            timestamp: ts,
            fills: fills
                .iter()
                .enumerate()
                .map(|(i, &(price, quantity, seq, maker_out))| FillRecord {
                    seq_num: first_seq + i as u64,
                    maker: self.maker_oo,
                    maker_order_id: order_id(price, seq),
                    maker_client_order_id: seq,
                    price,
                    quantity,
                    maker_out,
                })
                .collect(),
            removed: vec![],
        })
    }

    fn cancel(&self, price: u64, seq: u64, lots: u64) -> IndexedEvent {
        IndexedEvent::OrdersCancelled(OrdersCancelled {
            market: self.market,
            timestamp: T0 + 120,
            orders: vec![RemovedOrder {
                open_orders: self.maker_oo,
                order_id: order_id(price, seq),
                client_order_id: seq,
                side: ASK,
                base_lots: lots,
                reason: cancel_reason::OWNER,
            }],
        })
    }
}

fn order_id(price: u64, seq: u64) -> u128 {
    (u128::from(price) << 64) | u128::from(seq)
}

fn event_bytes(e: &IndexedEvent) -> Vec<u8> {
    match e {
        IndexedEvent::MarketInitialized(e) => e.data(),
        IndexedEvent::OrderPlaced(e) => e.data(),
        IndexedEvent::OrdersCancelled(e) => e.data(),
    }
}

fn tx(signature: &str, slot: u64, events: Vec<IndexedEvent>) -> DecodedTx {
    DecodedTx {
        signature: signature.into(),
        slot,
        events: events
            .into_iter()
            .map(|event| DecodedEvent {
                data: event_bytes(&event),
                event,
            })
            .collect(),
    }
}

async fn apply(pool: &PgPool, t: &DecodedTx) -> ferrox_indexer::store::ApplyStats {
    let mut db = pool.begin().await.unwrap();
    let stats = apply_tx(&mut db, PROGRAM, t).await.unwrap();
    db.commit().await.unwrap();
    stats
}

fn d(v: u64) -> BigDecimal {
    BigDecimal::from(v)
}

async fn order_state(
    pool: &PgPool,
    price: u64,
    seq: u64,
) -> (String, BigDecimal, BigDecimal, Option<String>) {
    sqlx::query_as(
        "SELECT status, filled_lots, remaining_lots, close_reason FROM orders WHERE order_id = $1",
    )
    .bind(BigDecimal::from(bigdecimal::num_bigint::BigInt::from(
        order_id(price, seq),
    )))
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Latest total of an ask level, from `book_updates`.
async fn ask_level(pool: &PgPool, price: u64) -> BigDecimal {
    sqlx::query_scalar(
        "SELECT quantity FROM book_updates WHERE side = 1 AND price = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(d(price))
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn applies_a_trading_sequence(pool: PgPool) {
    let f = Fixture::new();
    apply(&pool, &tx("s1", 10, vec![f.init()])).await;
    apply(
        &pool,
        &tx("s2", 11, vec![f.ask(1_000, 10, 1), f.ask(1_010, 10, 2)]),
    )
    .await;
    assert_eq!(ask_level(&pool, 1_000).await, d(10));
    assert_eq!(ask_level(&pool, 1_010).await, d(10));

    // Sweep: all of the 1000 ask and half of the 1010 ask, across two minutes.
    apply(
        &pool,
        &tx(
            "s3",
            12,
            vec![f.take(1_010, 12, &[(1_000, 10, 1, true)], 0, T0)],
        ),
    )
    .await;
    apply(
        &pool,
        &tx(
            "s4",
            13,
            vec![f.take(1_010, 5, &[(1_010, 5, 2, false)], 1, T0 + 60)],
        ),
    )
    .await;

    let first = order_state(&pool, 1_000, 1).await;
    assert_eq!(first, ("filled".into(), d(10), d(0), None));
    let second = order_state(&pool, 1_010, 2).await;
    assert_eq!(second, ("open".into(), d(5), d(5), None));
    assert_eq!(ask_level(&pool, 1_000).await, d(0));
    assert_eq!(ask_level(&pool, 1_010).await, d(5));

    // Taker placements: s3 expired its unfilled 2 lots, s4 filled fully.
    let takers: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT status, close_reason FROM orders WHERE order_id IS NULL ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        takers,
        [
            ("closed".into(), Some("expired".into())),
            ("filled".into(), None)
        ]
    );

    // Fills carry both sides and the exact notional (price × lots × tick).
    let fills: Vec<(BigDecimal, BigDecimal, BigDecimal, Option<String>, String)> = sqlx::query_as(
        "SELECT seq_num, price, quote_notional, maker_owner, taker_owner FROM fills ORDER BY seq_num",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(fills.len(), 2);
    assert_eq!(fills[0].2, d(10_000));
    assert_eq!(fills[1].2, d(5_050));
    assert_eq!(fills[0].3.as_deref(), Some(f.maker.to_string().as_str()));
    assert_eq!(fills[1].4, f.taker.to_string());

    // 1m: two candles; 1h: one candle covering both trades.
    let m1: Vec<(BigDecimal, BigDecimal, i64)> = sqlx::query_as(
        "SELECT open, close, trades FROM candles WHERE resolution = '1m' ORDER BY bucket",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(m1, [(d(1_000), d(1_000), 1), (d(1_010), d(1_010), 1)]);
    let h1: (BigDecimal, BigDecimal, BigDecimal, BigDecimal, BigDecimal, BigDecimal, i64) = sqlx::query_as(
        "SELECT open, high, low, close, base_lots, quote_notional, trades FROM candles WHERE resolution = '1h'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        h1,
        (d(1_000), d(1_010), d(1_000), d(1_010), d(15), d(15_050), 2)
    );

    // Cancel the rest.
    apply(&pool, &tx("s5", 14, vec![f.cancel(1_010, 2, 5)])).await;
    let second = order_state(&pool, 1_010, 2).await;
    assert_eq!(
        second,
        ("cancelled".into(), d(5), d(0), Some("owner".into()))
    );
    assert_eq!(ask_level(&pool, 1_010).await, d(0));

    let cursor = load_cursor(&pool, PROGRAM).await.unwrap();
    assert_eq!(cursor, Some(("s5".to_string(), 14)));
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn reapplying_a_transaction_changes_nothing(pool: PgPool) {
    let f = Fixture::new();
    let txs = [
        tx("s1", 10, vec![f.init()]),
        tx("s2", 11, vec![f.ask(1_000, 10, 1)]),
        tx(
            "s3",
            12,
            vec![f.take(1_000, 4, &[(1_000, 4, 1, false)], 0, T0)],
        ),
    ];
    for t in &txs {
        assert_eq!(apply(&pool, t).await.duplicate_events, 0);
    }
    let snapshot = || async {
        let q: (i64, i64, i64, i64, BigDecimal) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM fills),
                    (SELECT COUNT(*) FROM book_updates), (SELECT SUM(trades) FROM candles)::bigint,
                    (SELECT remaining_lots FROM orders WHERE order_id IS NOT NULL)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        q
    };
    let before = snapshot().await;
    // A restart re-reads the last transactions.
    for t in &txs {
        let stats = apply(&pool, t).await;
        assert_eq!(
            (stats.new_events, stats.duplicate_events),
            (0, t.events.len())
        );
    }
    assert_eq!(snapshot().await, before);
    assert_eq!(before.4, d(6));
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn events_for_unknown_markets_are_skipped(pool: PgPool) {
    let f = Fixture::new();
    // No MarketInitialized (e.g. indexing started after market creation).
    apply(&pool, &tx("s1", 10, vec![f.ask(1_000, 10, 1)])).await;
    let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(orders, 0);
    // The raw event is still archived for a later replay.
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(events, 1);
}

// ------------------------------------------------------------- backfill

/// A scripted chain: an ordered signature history and its transactions.
struct FakeChain {
    program: Pubkey,
    head: u64,
    history: Vec<(SigInfo, Vec<IndexedEvent>)>,
    /// Signatures the node "cannot serve yet".
    pending: Mutex<Vec<String>>,
    fetches: Mutex<HashMap<String, usize>>,
}

impl ChainSource for FakeChain {
    async fn slot(&self) -> Result<u64, SourceError> {
        Ok(self.head)
    }

    async fn signatures_after(
        &self,
        cursor: Option<&str>,
        start_slot: u64,
    ) -> Result<Vec<SigInfo>, SourceError> {
        let start = match cursor {
            Some(c) => self
                .history
                .iter()
                .position(|(s, _)| s.signature == c)
                .map_or(0, |i| i + 1),
            None => 0,
        };
        Ok(self.history[start..]
            .iter()
            .filter(|(s, _)| cursor.is_some() || s.slot >= start_slot)
            .map(|(s, _)| s.clone())
            .collect())
    }

    async fn transaction(&self, signature: &str) -> Result<Option<RawTx>, SourceError> {
        *self
            .fetches
            .lock()
            .unwrap()
            .entry(signature.to_string())
            .or_default() += 1;
        if self.pending.lock().unwrap().iter().any(|p| p == signature) {
            return Ok(None);
        }
        let (info, events) = self
            .history
            .iter()
            .find(|(s, _)| s.signature == signature)
            .unwrap();
        let inner = events
            .iter()
            .map(|e| {
                let mut data = anchor_lang::event::EVENT_IX_TAG_LE.to_vec();
                data.extend(event_bytes(e));
                RawInner {
                    outer_index: 0,
                    program_id_index: 1,
                    data,
                }
            })
            .collect();
        Ok(Some(RawTx {
            signature: signature.into(),
            slot: info.slot,
            failed: false,
            account_keys: vec![Pubkey::new_unique(), self.program],
            inner,
        }))
    }

    async fn accounts(&self, _keys: &[Pubkey]) -> Result<AccountsAt, SourceError> {
        Ok(AccountsAt {
            slot: self.head,
            data: vec![],
        })
    }
}

fn sig(signature: &str, slot: u64, failed: bool) -> SigInfo {
    SigInfo {
        signature: signature.into(),
        slot,
        failed,
    }
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn backfills_from_the_cursor_and_retries_unavailable_transactions(pool: PgPool) {
    let program: Pubkey = PROGRAM.parse().unwrap();
    let f = Fixture::new();
    let chain = FakeChain {
        program,
        head: 20,
        history: vec![
            (sig("a", 5, false), vec![f.init()]),
            (sig("b", 6, true), vec![]),
            (sig("c", 7, false), vec![f.ask(1_000, 10, 1)]),
            (
                sig("d", 8, false),
                vec![f.take(1_000, 3, &[(1_000, 3, 1, false)], 0, T0)],
            ),
        ],
        pending: Mutex::new(vec!["d".into()]),
        fetches: Mutex::default(),
    };
    let config = IngestConfig {
        program_id: program,
        start_slot: 0,
        poll_interval: std::time::Duration::from_millis(10),
        fetch_concurrency: 4,
    };
    let progress = Progress::default();

    // "d" is not served yet: the pass stops before it, without a gap.
    let first = run_pass(&chain, &pool, &config, &progress).await.unwrap();
    assert!(!first.complete);
    assert_eq!(first.transactions, 3);
    assert_eq!(
        load_cursor(&pool, PROGRAM).await.unwrap(),
        Some(("c".into(), 7))
    );
    assert_eq!(progress.synced_slot(), 0);

    chain.pending.lock().unwrap().clear();
    let second = run_pass(&chain, &pool, &config, &progress).await.unwrap();
    assert!(second.complete);
    assert_eq!((second.transactions, second.new_events), (1, 1));
    assert_eq!(
        load_cursor(&pool, PROGRAM).await.unwrap(),
        Some(("d".into(), 8))
    );
    assert_eq!(progress.synced_slot(), 20);
    // Nothing before the cursor was fetched again; the failed tx never was.
    let fetches = chain.fetches.lock().unwrap().clone();
    assert_eq!(fetches.get("a"), Some(&1));
    assert_eq!(fetches.get("b"), None);
    assert_eq!(fetches.get("d"), Some(&2));

    let fills: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM fills")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(fills, 1);

    // Idle pass: nothing new.
    let third = run_pass(&chain, &pool, &config, &progress).await.unwrap();
    assert_eq!((third.transactions, third.complete), (0, true));
}
