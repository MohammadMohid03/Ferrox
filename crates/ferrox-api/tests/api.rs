//! API tests against a database populated through the real indexer store.

use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use anchor_lang::Event;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use ferrox_api::config::HttpConfig;
use ferrox_api::feed::Kind;
use ferrox_api::state::AppState;
use ferrox_client::events::IndexedEvent;
use ferrox_clob::events::{FillRecord, MarketInitialized, OrderPlaced};
use ferrox_indexer::decode::{DecodedEvent, DecodedTx};
use serde_json::Value;
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;

const PROGRAM: &str = "859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5";
const T0: u64 = 1_700_000_000;

struct World {
    market: Pubkey,
    maker: Pubkey,
    taker: Pubkey,
}

fn order_id(price: u64, seq: u64) -> u128 {
    (u128::from(price) << 64) | u128::from(seq)
}

fn data(e: &IndexedEvent) -> Vec<u8> {
    match e {
        IndexedEvent::MarketInitialized(e) => e.data(),
        IndexedEvent::OrderPlaced(e) => e.data(),
        IndexedEvent::OrdersCancelled(e) => e.data(),
    }
}

async fn apply(pool: &PgPool, signature: &str, slot: u64, events: Vec<IndexedEvent>) {
    let tx = DecodedTx {
        signature: signature.into(),
        slot,
        events: events
            .into_iter()
            .map(|event| DecodedEvent {
                data: data(&event),
                event,
            })
            .collect(),
    };
    let mut db = pool.begin().await.unwrap();
    ferrox_indexer::store::apply_tx(&mut db, PROGRAM, &tx)
        .await
        .unwrap();
    db.commit().await.unwrap();
}

fn place(w: &World, owner: Pubkey, side: u8, price: u64, lots: u64, seq: u64) -> IndexedEvent {
    IndexedEvent::OrderPlaced(OrderPlaced {
        market: w.market,
        open_orders: Pubkey::new_unique(),
        owner,
        side,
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

fn take(w: &World, price: u64, lots: u64, maker_seq: u64, seq_num: u64) -> IndexedEvent {
    IndexedEvent::OrderPlaced(OrderPlaced {
        market: w.market,
        open_orders: Pubkey::new_unique(),
        owner: w.taker,
        side: 0,
        order_type: 2,
        limit_price: price,
        max_base_lots: lots,
        client_order_id: 7,
        base_lots_filled: lots,
        quote_notional: price * lots,
        taker_fee: 0,
        posted_order_id: None,
        posted_base_lots: 0,
        expired_base_lots: 0,
        timestamp: T0 + 30,
        fills: vec![FillRecord {
            seq_num,
            maker: Pubkey::new_unique(),
            maker_order_id: order_id(price, maker_seq),
            maker_client_order_id: maker_seq,
            price,
            quantity: lots,
            maker_out: false,
        }],
        removed: vec![],
    })
}

/// A market (1 lot = 0.001 base, 1 tick = 0.001 quote per base) with two
/// bids, two asks and one trade.
async fn seed(pool: &PgPool) -> World {
    let w = World {
        market: Pubkey::new_unique(),
        maker: Pubkey::new_unique(),
        taker: Pubkey::new_unique(),
    };
    let init = IndexedEvent::MarketInitialized(MarketInitialized {
        market: w.market,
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
    });
    apply(pool, "s1", 10, vec![init]).await;
    apply(
        pool,
        "s2",
        11,
        vec![
            place(&w, w.maker, 0, 1_490, 20, 1),
            place(&w, w.maker, 0, 1_480, 5, 2),
            place(&w, w.maker, 1, 1_500, 10, 3),
            place(&w, w.maker, 1, 1_500, 4, 4),
        ],
    )
    .await;
    apply(pool, "s3", 12, vec![take(&w, 1_500, 3, 3, 0)]).await;
    w
}

fn router(pool: PgPool) -> Router {
    ferrox_api::app(AppState::new(pool, None), &HttpConfig::default()).unwrap()
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let res = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn markets_and_orderbook(pool: PgPool) {
    let w = seed(&pool).await;
    let app = router(pool);

    let (status, body) = get(&app, "/markets").await;
    assert_eq!(status, StatusCode::OK);
    let m = &body["data"][0];
    assert_eq!(m["address"], w.market.to_string());
    assert_eq!(m["min_size"], "0.001");
    assert_eq!(m["tick_price"], "0.001");
    assert_eq!(m["base_lot_size"], "1000000");
    assert!(body["next_cursor"].is_null());

    let (status, book) = get(&app, &format!("/markets/{}/orderbook?depth=10", w.market)).await;
    assert_eq!(status, StatusCode::OK);
    // Bids best first; asks aggregated (10 + 4 − 3 filled = 11 lots).
    assert_eq!(book["bids"][0]["price"], "1.49");
    assert_eq!(book["bids"][0]["lots"], "20");
    assert_eq!(book["bids"][0]["size"], "0.02");
    assert_eq!(book["bids"][1]["price"], "1.48");
    assert_eq!(book["asks"][0]["price"], "1.5");
    assert_eq!(book["asks"][0]["lots"], "11");
    assert_eq!(book["asks"][0]["orders"], 2);
    assert!(book["seq"].as_i64().unwrap() > 0);

    let (_, book) = get(&app, &format!("/markets/{}/orderbook?depth=1", w.market)).await;
    assert_eq!(book["bids"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn trades_candles_and_user_orders(pool: PgPool) {
    let w = seed(&pool).await;
    let app = router(pool);

    let (status, trades) = get(&app, &format!("/markets/{}/trades", w.market)).await;
    assert_eq!(status, StatusCode::OK);
    let t = &trades["data"][0];
    assert_eq!(t["side"], "buy");
    assert_eq!(t["price"], "1.5");
    assert_eq!(t["size"], "0.003");
    assert_eq!(t["quote_amount"], "0.0045");
    assert_eq!(t["taker"], w.taker.to_string());
    assert_eq!(t["maker"], w.maker.to_string());

    let range = format!("from={}&to={}", T0 - 3600, T0 + 3600);
    let (status, candles) = get(
        &app,
        &format!("/markets/{}/candles?resolution=1h&{range}", w.market),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(candles[0]["open"], "1.5");
    assert_eq!(candles[0]["base_volume"], "0.003");
    assert_eq!(candles[0]["trades"], 1);

    // Pagination: 4 maker orders, 3 per page.
    let base = format!("/users/{}/orders?limit=3", w.maker);
    let (_, page1) = get(&app, &base).await;
    assert_eq!(page1["data"].as_array().unwrap().len(), 3);
    let cursor = page1["next_cursor"].as_i64().unwrap();
    let (_, page2) = get(&app, &format!("{base}&before={cursor}")).await;
    assert_eq!(page2["data"].as_array().unwrap().len(), 1);
    assert!(page2["next_cursor"].is_null());

    let (_, open) = get(&app, &format!("/users/{}/orders?status=open", w.maker)).await;
    let partially = open["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["filled"] == "0.003")
        .unwrap();
    assert_eq!(partially["remaining"], "0.007");
    assert_eq!(partially["status"], "open");

    let (_, taker) = get(&app, &format!("/users/{}/orders", w.taker)).await;
    assert_eq!(taker["data"][0]["status"], "filled");
    assert!(taker["data"][0]["order_id"].is_null());
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn invalid_input_gets_structured_errors(pool: PgPool) {
    let w = seed(&pool).await;
    let app = router(pool);
    let unknown = Pubkey::new_unique();
    let cases = [
        (
            "/markets/not-a-key/orderbook".to_string(),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/markets/{unknown}/orderbook"),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            format!("/markets/{}/orderbook?depth=0", w.market),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/markets/{}/orderbook?depth=abc", w.market),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/markets/{}/candles?resolution=2m", w.market),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/markets/{}/candles?from=10&to=5", w.market),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/markets/{}/trades?limit=5000", w.market),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            format!("/users/{}/orders?status=weird", w.maker),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
    ];
    for (uri, status, code) in cases {
        let (got, body) = get(&app, &uri).await;
        assert_eq!(got, status, "{uri}");
        assert_eq!(body["error"]["code"], code, "{uri}");
        assert!(body["error"]["message"].is_string(), "{uri}");
    }
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn openapi_health_and_request_ids(pool: PgPool) {
    let app = router(pool);
    let (status, spec) = get(&app, "/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    for path in [
        "/markets",
        "/markets/{id}",
        "/markets/{id}/orderbook",
        "/markets/{id}/trades",
        "/markets/{id}/candles",
        "/users/{pubkey}/orders",
    ] {
        assert!(
            spec["paths"][path]["get"].is_object(),
            "{path} missing from OpenAPI"
        );
    }
    assert!(spec["components"]["schemas"]["OrderBook"].is_object());

    let (status, health) = get(&app, "/health").await;
    assert_eq!(
        (status, health["status"].as_str()),
        (StatusCode::OK, Some("ok"))
    );

    let res = app
        .clone()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(res.headers().contains_key("x-request-id"));
    let cors = app
        .clone()
        .oneshot(
            Request::get("/health")
                .header("origin", "https://example.org")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cors.headers()["access-control-allow-origin"], "*");
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn rate_limit_is_per_client_ip(pool: PgPool) {
    let http = HttpConfig {
        rate_limit_rps: 1,
        rate_limit_burst: 2,
        ..HttpConfig::default()
    };
    let app = ferrox_api::app(AppState::new(pool, None), &http).unwrap();
    let call = |ip: &'static str| {
        let app = app.clone();
        async move {
            let req = Request::get("/markets")
                .header("x-forwarded-for", ip)
                .body(Body::empty())
                .unwrap();
            app.oneshot(req).await.unwrap()
        }
    };
    assert_eq!(call("10.0.0.1").await.status(), StatusCode::OK);
    assert_eq!(call("10.0.0.1").await.status(), StatusCode::OK);
    let limited = call("10.0.0.1").await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = axum::body::to_bytes(limited.into_body(), 1 << 16)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    // Another client is unaffected; /health is not limited.
    assert_eq!(call("10.0.0.2").await.status(), StatusCode::OK);
    let health = app
        .clone()
        .oneshot(
            Request::get("/health")
                .header("x-forwarded-for", "10.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
}

#[sqlx::test(migrator = "ferrox_indexer::MIGRATOR")]
async fn feed_delivers_trades_and_book_deltas_after_commit(pool: PgPool) {
    let w = seed(&pool).await;
    let state = AppState::new(pool.clone(), None);
    let (stop_tx, stop_rx) = watch::channel(false);
    let feed = tokio::spawn(state.feed.clone().run(stop_rx));
    let mut rx = state.feed.subscribe(&w.market.to_string()).await.unwrap();
    // Let the listener connect before the write.
    tokio::time::sleep(Duration::from_millis(300)).await;

    apply(&pool, "s4", 13, vec![take(&w, 1_500, 2, 3, 1)]).await;

    let mut trade = None;
    let mut delta = None;
    while trade.is_none() || delta.is_none() {
        let item = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("feed timed out")
            .unwrap();
        let v: Value = serde_json::from_str(&item.json).unwrap();
        match item.kind {
            Kind::Trade => trade = Some(v),
            Kind::Book => delta = Some((item.seq, v)),
        }
    }
    let trade = trade.unwrap();
    assert_eq!(trade["type"], "trade");
    assert_eq!(trade["size"], "0.002");
    // Same fields as the REST trade.
    let (_, rest) = get(
        &ferrox_api::app(state.clone(), &HttpConfig::default()).unwrap(),
        &format!("/markets/{}/trades", w.market),
    )
    .await;
    let r = &rest["data"][0];
    for field in [
        "id",
        "side",
        "price",
        "size",
        "quote_amount",
        "taker",
        "maker",
    ] {
        assert_eq!(trade[field], r[field], "{field}");
    }
    let (seq, delta) = delta.unwrap();
    assert_eq!(delta["type"], "book_delta");
    assert_eq!(delta["side"], "asks");
    assert_eq!(delta["price"], "1.5");
    assert_eq!(delta["lots"], "9");
    assert_eq!(delta["seq"], seq);

    let _ = stop_tx.send(true);
    feed.await.unwrap();
}
