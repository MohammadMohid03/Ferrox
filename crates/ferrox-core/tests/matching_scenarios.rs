//! Deterministic matching scenarios.

mod common;

use common::{key, order, params, Sim};
use ferrox_core::critbit::MAX_ORDERS_PER_SIDE;
use ferrox_core::events::{Event, OutReason, EVENT_QUEUE_CAPACITY};
use ferrox_core::matching::{OrderType, SelfTradeBehavior, MAX_FILLS_LIMIT};
use ferrox_core::open_orders::MAX_OPEN_ORDERS;
use ferrox_core::units::Side;
use ferrox_core::CoreError;

const RICH: u64 = 1_000_000_000_000;

fn sim(users: usize) -> Sim {
    let mut s = Sim::new(params(), users);
    for u in 0..users {
        s.deposit(u, RICH, RICH);
    }
    s
}

#[test]
fn limit_order_rests_and_locks() {
    let mut s = sim(1);
    let out = s
        .place(0, &order(Side::Bid, 50, 10, OrderType::Limit))
        .unwrap();
    let posted = out.posted.unwrap();
    assert_eq!(out.base_lots_filled, 0);
    let p = params();
    // 50 ticks * 10 lots * 7 = 3500 notional, + ceil(3500 * 9 / 10000) = 4.
    assert_eq!(posted.lock, 3_504);
    assert_eq!(s.users[0].quote_locked, 3_504);
    assert_eq!(s.users[0].quote_free, RICH - 3_504);
    assert_eq!(
        p.bid_lock(posted.order_id.price().unwrap(), posted.base_lots)
            .unwrap(),
        3_504
    );
    s.assert_invariants();
}

#[test]
fn partial_fill_then_crank_settles_maker() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 10, OrderType::Limit))
        .unwrap();
    let out = s
        .place(1, &order(Side::Bid, 100, 4, OrderType::Limit))
        .unwrap();
    assert_eq!(out.base_lots_filled, 4);
    assert_eq!(out.quote_notional, 100 * 4 * 7);
    assert_eq!(out.taker_fee, 7); // ceil(2800 * 25 / 10000)
    assert!(out.posted.is_none());
    // Taker settles immediately.
    assert_eq!(s.users[1].base_free, RICH + 400);
    assert_eq!(s.users[1].quote_free, RICH - 2_807);
    // The maker's resting order shrank to 6 lots.
    assert_eq!(s.asks.iter(true).next().unwrap().1.quantity, 6);
    assert_eq!(s.queue.len(), 1);
    s.crank();
    assert_eq!(s.users[0].quote_free, RICH + 2_800 - 3); // ceil(2800 * 9 / 1e4)
    assert_eq!(s.users[0].base_locked, 600);
    assert_eq!(s.fees, 10);
    s.assert_invariants();
}

#[test]
fn multi_level_sweep_respects_price_time_priority() {
    let mut s = sim(4);
    s.place(0, &order(Side::Ask, 101, 5, OrderType::Limit))
        .unwrap();
    s.place(1, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap();
    s.place(2, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap();
    s.place(0, &order(Side::Ask, 103, 5, OrderType::Limit))
        .unwrap();
    let out = s
        .place(3, &order(Side::Bid, 102, 12, OrderType::Limit))
        .unwrap();
    assert_eq!(out.fills, 3);
    assert_eq!(out.base_lots_filled, 12);
    assert_eq!(out.quote_notional, (100 * 5 + 100 * 5 + 101 * 2) * 7);
    let fills: Vec<(u8, u64, u64)> = s
        .queue
        .iter()
        .map(|e| match e.decode().unwrap() {
            Event::Fill(f) => (f.maker[0], f.price, f.quantity),
            Event::Out(_) => panic!("unexpected out"),
        })
        .collect();
    // User 1 placed at 100 before user 2, so is filled first.
    assert_eq!(fills, vec![(2, 100, 5), (3, 100, 5), (1, 101, 2)]);
    assert_eq!(s.best_ask(), Some(101));
    s.crank();
    s.assert_invariants();
}

#[test]
fn limit_remainder_posts_after_sweep() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 3, OrderType::Limit))
        .unwrap();
    let out = s
        .place(1, &order(Side::Bid, 105, 10, OrderType::Limit))
        .unwrap();
    assert_eq!(out.base_lots_filled, 3);
    assert_eq!(out.posted.unwrap().base_lots.get(), 7);
    assert_eq!(s.best_bid(), Some(105));
    assert_eq!(s.best_ask(), None);
    s.crank();
    s.assert_invariants();
}

#[test]
fn post_only_rejects_crossing_and_rests_otherwise() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 3, OrderType::Limit))
        .unwrap();
    let err = s
        .place(1, &order(Side::Bid, 100, 1, OrderType::PostOnly))
        .unwrap_err();
    assert_eq!(err, CoreError::PostOnlyWouldCross);
    let out = s
        .place(1, &order(Side::Bid, 99, 1, OrderType::PostOnly))
        .unwrap();
    assert!(out.posted.is_some());
    s.assert_invariants();
}

#[test]
fn ioc_drops_remainder() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 3, OrderType::Limit))
        .unwrap();
    let out = s
        .place(1, &order(Side::Bid, 100, 10, OrderType::ImmediateOrCancel))
        .unwrap();
    assert_eq!(out.base_lots_filled, 3);
    assert_eq!(out.expired_lots, 7);
    assert!(out.posted.is_none());
    assert_eq!(s.best_bid(), None);
    s.crank();
    s.assert_invariants();
}

#[test]
fn fok_is_all_or_nothing() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 3, OrderType::Limit))
        .unwrap();
    s.place(0, &order(Side::Ask, 110, 3, OrderType::Limit))
        .unwrap();
    let before = s.users[1];
    let err = s
        .place(1, &order(Side::Bid, 105, 4, OrderType::FillOrKill))
        .unwrap_err();
    assert_eq!(err, CoreError::FillOrKillNotFilled);
    assert_eq!(s.users[1].quote_free, before.quote_free);
    assert_eq!(s.queue.len(), 0, "failed FOK emits nothing");
    let out = s
        .place(1, &order(Side::Bid, 110, 6, OrderType::FillOrKill))
        .unwrap();
    assert_eq!(out.base_lots_filled, 6);
    s.crank();
    s.assert_invariants();
}

#[test]
fn self_trade_cancel_resting() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap();
    s.place(1, &order(Side::Ask, 101, 5, OrderType::Limit))
        .unwrap();
    let out = s
        .place(0, &order(Side::Bid, 101, 5, OrderType::Limit))
        .unwrap();
    assert_eq!(out.self_trade_cancels, 1);
    assert_eq!(out.base_lots_filled, 5);
    let kinds: Vec<&str> = s
        .queue
        .iter()
        .map(|e| match e.decode().unwrap() {
            Event::Fill(_) => "fill",
            Event::Out(o) => {
                assert_eq!(o.reason, OutReason::SelfTrade as u8);
                "out"
            }
        })
        .collect();
    assert_eq!(kinds, vec!["out", "fill"]);
    s.crank();
    s.assert_invariants();
}

#[test]
fn self_trade_cancel_taking_stops_and_never_posts() {
    let mut s = sim(2);
    s.place(0, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap();
    s.place(1, &order(Side::Ask, 101, 5, OrderType::Limit))
        .unwrap();
    let mut o = order(Side::Bid, 101, 8, OrderType::Limit);
    o.self_trade = SelfTradeBehavior::CancelTaking;
    let out = s.place(0, &o).unwrap();
    assert_eq!(out.base_lots_filled, 0);
    assert_eq!(out.expired_lots, 8);
    assert!(out.posted.is_none());
    assert_eq!(s.best_ask(), Some(100), "own order untouched");
    s.assert_invariants();
}

#[test]
fn self_trade_abort() {
    let mut s = sim(1);
    s.place(0, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap();
    let mut o = order(Side::Bid, 100, 1, OrderType::Limit);
    o.self_trade = SelfTradeBehavior::AbortTransaction;
    assert_eq!(s.place(0, &o).unwrap_err(), CoreError::SelfTrade);
}

#[test]
fn match_limit_expires_rest_instead_of_crossing() {
    let mut s = sim(2);
    for i in 0..5 {
        s.place(0, &order(Side::Ask, 100 + i, 1, OrderType::Limit))
            .unwrap();
    }
    let mut o = order(Side::Bid, 200, 10, OrderType::Limit);
    o.max_fills = 2;
    let out = s.place(1, &o).unwrap();
    assert_eq!(out.fills, 2);
    assert_eq!(out.expired_lots, 8);
    assert!(out.posted.is_none());
    s.assert_not_crossed();
    o.max_fills = 0;
    assert_eq!(s.place(1, &o).unwrap_err(), CoreError::InvalidMatchLimit);
    o.max_fills = MAX_FILLS_LIMIT + 1;
    assert_eq!(s.place(1, &o).unwrap_err(), CoreError::InvalidMatchLimit);
}

#[test]
fn insufficient_funds_rejected_atomically() {
    let mut s = Sim::new(params(), 2);
    s.deposit(0, 1_000, 0);
    s.deposit(1, 0, 3_000);
    s.place(0, &order(Side::Ask, 100, 4, OrderType::Limit))
        .unwrap();
    // 4 lots @100 = 2800 + fee 7 = 2807 <= 3000: fine. 5 lots would also
    // post 1 lot @100 (700 + 1 fee) => 3508 > 3000.
    let err = s
        .place(1, &order(Side::Bid, 100, 5, OrderType::Limit))
        .unwrap_err();
    assert_eq!(err, CoreError::InsufficientFunds);
    assert_eq!(s.asks.len(), 1);
    assert!(s.queue.is_empty());
    s.place(1, &order(Side::Bid, 100, 4, OrderType::Limit))
        .unwrap();
    s.crank();
    s.assert_invariants();
    // An ask needs base in lots: 11 lots = 1100 > 600 remaining.
    assert_eq!(
        s.place(0, &order(Side::Ask, 100, 11, OrderType::Limit))
            .unwrap_err(),
        CoreError::InsufficientFunds
    );
}

#[test]
fn cancel_releases_and_cancel_race_reports_not_found() {
    let mut s = sim(2);
    let id = s
        .place(0, &order(Side::Ask, 100, 5, OrderType::Limit))
        .unwrap()
        .posted
        .unwrap()
        .order_id;
    // Someone else cannot cancel it.
    assert_eq!(s.cancel(1, id).unwrap_err(), CoreError::OrderNotFound);
    // Fully filled but not yet cranked: the order left the book, so the
    // owner's cancel loses the race with a clean error.
    s.place(1, &order(Side::Bid, 100, 5, OrderType::Limit))
        .unwrap();
    assert_eq!(s.cancel(0, id).unwrap_err(), CoreError::OrderNotFound);
    s.crank();
    s.assert_invariants();

    let id = s
        .place(0, &order(Side::Bid, 90, 5, OrderType::Limit))
        .unwrap()
        .posted
        .unwrap()
        .order_id;
    // Partially filled, then cancelled before the crank: both paths release
    // their share and the lock nets to zero.
    s.place(1, &order(Side::Ask, 90, 2, OrderType::Limit))
        .unwrap();
    s.cancel(0, id).unwrap();
    s.crank();
    s.assert_invariants();
    assert_eq!(s.users[0].quote_locked, 0);
}

#[test]
fn full_book_evicts_worst_only_for_better_price() {
    // Order slots are capped per user, so spread the side over many users.
    let users = MAX_ORDERS_PER_SIDE / MAX_OPEN_ORDERS + 1;
    let mut s = sim(users);
    for i in 0..MAX_ORDERS_PER_SIDE {
        let price = 100 + (i as u64 % 50);
        s.place(
            i / MAX_OPEN_ORDERS,
            &order(Side::Bid, price, 1, OrderType::Limit),
        )
        .unwrap_or_else(|e| panic!("order {i}: {e}"));
    }
    assert!(s.bids.is_full());
    let newcomer = users - 1;
    assert_eq!(
        s.place(newcomer, &order(Side::Bid, 100, 1, OrderType::Limit))
            .unwrap_err(),
        CoreError::BookFull,
        "an order no better than the worst cannot evict"
    );
    let out = s
        .place(newcomer, &order(Side::Bid, 200, 1, OrderType::Limit))
        .unwrap();
    let evicted = out.evicted.unwrap();
    assert_eq!(evicted.order_id.price_ticks(), 100);
    // Among equal prices the newest (lowest priority) order is evicted.
    // Orders at 100 were placed at i = 0, 50, ..., 500; i = 500 is newest.
    assert_eq!(evicted.owner, key(500 / MAX_OPEN_ORDERS));
    assert_eq!(s.bids.len(), MAX_ORDERS_PER_SIDE);
    s.crank();
    s.assert_invariants();
}

#[test]
fn event_queue_full_is_atomic() {
    let mut s = sim(2);
    let total = EVENT_QUEUE_CAPACITY as u64 + 10;
    s.place(0, &order(Side::Ask, 100, total, OrderType::Limit))
        .unwrap();
    for _ in 0..EVENT_QUEUE_CAPACITY {
        s.place(1, &order(Side::Bid, 100, 1, OrderType::ImmediateOrCancel))
            .unwrap();
    }
    assert_eq!(s.queue.len(), EVENT_QUEUE_CAPACITY);
    let before = s.users[1];
    let err = s
        .place(1, &order(Side::Bid, 100, 1, OrderType::ImmediateOrCancel))
        .unwrap_err();
    assert_eq!(err, CoreError::EventQueueFull);
    assert_eq!(s.users[1].quote_free, before.quote_free);
    assert_eq!(s.asks.iter(true).next().unwrap().1.quantity, 10);
    s.crank();
    s.assert_invariants();
    s.place(1, &order(Side::Bid, 100, 1, OrderType::ImmediateOrCancel))
        .unwrap();
}
