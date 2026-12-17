//! `place_order`, `cancel_*` and `consume_events`.

// `TxResult` mirrors LiteSVM's own large error type; boxing it in tests buys nothing.
#![allow(clippy::result_large_err)]

mod common;

use anchor_lang::solana_program::instruction::AccountMeta;
use common::*;
use ferrox_client::{self as client, OrderTypeArg, SelfTradeArg, SideArg};
use ferrox_core::events::{Event, EVENT_QUEUE_CAPACITY};
use ferrox_core::matching::best_price;
use ferrox_core::open_orders::MAX_OPEN_ORDERS;
use ferrox_core::units::Side;

const BASE: u64 = 1_000_000_000_000; // 1000 base tokens
const QUOTE: u64 = 1_000_000_000_000; // 1M quote tokens

fn env2() -> (Env, Trader, Trader) {
    let mut env = Env::new();
    let a = env.trader(BASE, QUOTE);
    let b = env.trader(BASE, QUOTE);
    (env, a, b)
}

fn best(env: &Env, side: SideArg) -> Option<u64> {
    let book = env.book(side);
    best_price(
        &book.tree,
        if side == SideArg::Bid {
            Side::Bid
        } else {
            Side::Ask
        },
    )
}

#[test]
fn limit_order_rests_and_locks() {
    let (mut env, a, _) = env2();
    ok(env.place(&a, limit(SideArg::Bid, 2_000, 50)));
    let oo = env.open_orders(&a.key());
    let notional: u64 = 2_000 * 50;
    assert_eq!(
        oo.state.quote_locked,
        notional + (notional * 5).div_ceil(10_000)
    );
    assert_eq!(oo.state.open_order_count(), 1);
    assert_eq!(best(&env, SideArg::Bid), Some(2_000));
    assert_eq!(env.market().order_seq, 1);
}

#[test]
fn partial_fill_settles_taker_now_and_maker_on_crank() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Ask, 3_000, 100)));
    ok(env.place(&b, limit(SideArg::Bid, 3_000, 40)));
    let tb = env.open_orders(&b.key());
    let notional: u64 = 3_000 * 40;
    let taker_fee = (notional * 20).div_ceil(10_000);
    assert_eq!(tb.state.base_free, BASE + 40 * DEFAULT_ARGS.base_lot_size);
    assert_eq!(tb.state.quote_free, QUOTE - notional - taker_fee);
    assert_eq!(env.event_queue().queue.len(), 1);
    let before = env.open_orders(&a.key());
    assert_eq!(
        before.state.quote_free, QUOTE,
        "maker unsettled before crank"
    );
    env.crank();
    let ta = env.open_orders(&a.key());
    assert_eq!(
        ta.state.quote_free,
        QUOTE + notional - (notional * 5).div_ceil(10_000)
    );
    assert_eq!(ta.state.base_locked, 60 * DEFAULT_ARGS.base_lot_size);
    assert_eq!(
        env.book(SideArg::Ask)
            .tree
            .iter(true)
            .next()
            .unwrap()
            .1
            .quantity,
        60
    );
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn multi_level_sweep() {
    let mut env = Env::new();
    let makers: Vec<Trader> = (0..3).map(|_| env.trader(BASE, QUOTE)).collect();
    let taker = env.trader(BASE, QUOTE);
    ok(env.place(&makers[0], limit(SideArg::Ask, 1_010, 10)));
    ok(env.place(&makers[1], limit(SideArg::Ask, 1_000, 10)));
    ok(env.place(&makers[2], limit(SideArg::Ask, 1_020, 10)));
    let meta = ok(env.place(&taker, limit(SideArg::Bid, 1_015, 25)));
    let placed = order_placed(&meta);
    let event_fills: Vec<(u64, u64)> = placed.fills.iter().map(|f| (f.price, f.quantity)).collect();
    assert_eq!(event_fills, vec![(1_000, 10), (1_010, 10)]);
    assert_eq!(placed.base_lots_filled, 20);
    assert_eq!(placed.posted_base_lots, 5);
    assert_eq!(
        placed.posted_order_id.map(|id| (id >> 64) as u64),
        Some(1_015)
    );
    let fills: Vec<(u64, u64)> = env
        .event_queue()
        .queue
        .iter()
        .map(|e| match e.decode().unwrap() {
            Event::Fill(f) => (f.price, f.quantity),
            Event::Out(_) => panic!("unexpected out"),
        })
        .collect();
    assert_eq!(fills, vec![(1_000, 10), (1_010, 10)]);
    // 5 lots remain at 1015 as a resting bid; asks keep 1020.
    assert_eq!(best(&env, SideArg::Bid), Some(1_015));
    assert_eq!(best(&env, SideArg::Ask), Some(1_020));
    env.crank();
    let mut all: Vec<&Trader> = makers.iter().collect();
    all.push(&taker);
    env.assert_conserved(&all);
}

#[test]
fn post_only_and_ioc_and_fok() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 10)));
    let po = with_type(limit(SideArg::Bid, 1_000, 1), OrderTypeArg::PostOnly);
    assert_anchor_err(env.place(&b, po), "PostOnlyWouldCross");
    ok(env.place(
        &b,
        with_type(limit(SideArg::Bid, 999, 1), OrderTypeArg::PostOnly),
    ));

    let fok = with_type(limit(SideArg::Bid, 1_000, 11), OrderTypeArg::FillOrKill);
    assert_anchor_err(env.place(&b, fok), "FillOrKillNotFilled");
    assert!(env.event_queue().queue.is_empty());

    let ioc = with_type(
        limit(SideArg::Bid, 1_000, 15),
        OrderTypeArg::ImmediateOrCancel,
    );
    ok(env.place(&b, ioc));
    assert_eq!(best(&env, SideArg::Ask), None);
    assert_eq!(
        best(&env, SideArg::Bid),
        Some(999),
        "IOC remainder not posted"
    );
    env.crank();
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn self_trade_prevention_modes() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 5)));
    ok(env.place(&b, limit(SideArg::Ask, 1_001, 5)));

    let mut abort = limit(SideArg::Bid, 1_001, 5);
    abort.self_trade = SelfTradeArg::AbortTransaction;
    assert_anchor_err(env.place(&a, abort), "SelfTrade");

    let mut take = limit(SideArg::Bid, 1_001, 5);
    take.self_trade = SelfTradeArg::CancelTaking;
    ok(env.place(&a, take));
    assert_eq!(best(&env, SideArg::Ask), Some(1_000), "own order untouched");
    assert_eq!(best(&env, SideArg::Bid), None, "taker not posted");

    let rest = limit(SideArg::Bid, 1_001, 5);
    ok(env.place(&a, rest));
    assert_eq!(
        best(&env, SideArg::Ask),
        None,
        "own ask cancelled, b's filled"
    );
    env.crank();
    let oo = env.open_orders(&a.key());
    assert_eq!(oo.state.base_locked, 0);
    assert_eq!(oo.state.open_order_count(), 0);
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn place_order_validation_errors() {
    let (mut env, a, _) = env2();
    assert_anchor_err(env.place(&a, limit(SideArg::Bid, 0, 1)), "InvalidPrice");
    assert_anchor_err(env.place(&a, limit(SideArg::Bid, 1, 0)), "InvalidQuantity");
    let mut bad = limit(SideArg::Bid, 1, 1);
    bad.max_fills = 0;
    assert_anchor_err(env.place(&a, bad), "InvalidMatchLimit");
    bad.max_fills = 65;
    assert_anchor_err(env.place(&a, bad), "InvalidMatchLimit");
    let poor = env.trader(0, 10);
    assert_anchor_err(
        env.place(&poor, limit(SideArg::Bid, 1_000, 1)),
        "InsufficientFunds",
    );
    assert_anchor_err(
        env.place(&poor, limit(SideArg::Ask, 1_000, 1)),
        "InsufficientFunds",
    );
}

#[test]
fn place_order_rejects_swapped_or_foreign_books() {
    let (mut env, a, _) = env2();
    let mut keys = env.keys;
    std::mem::swap(&mut keys.bids, &mut keys.asks);
    let ix = client::place_order(&keys, &a.key(), limit(SideArg::Bid, 1, 1));
    assert_anchor_err(env.send(&[ix], &[&a.kp]), "ConstraintHasOne");

    // Books of a different market are rejected too.
    let other = Env::new();
    let mut keys = env.keys;
    keys.event_queue = other.keys.event_queue;
    let ix = client::place_order(&keys, &a.key(), limit(SideArg::Bid, 1, 1));
    assert!(env.send(&[ix], &[&a.kp]).is_err());
}

#[test]
fn place_order_requires_owner_signature() {
    let (mut env, a, b) = env2();
    let mut ix = client::place_order(&env.keys, &a.key(), limit(SideArg::Bid, 1, 1));
    ix.accounts[0] = AccountMeta::new_readonly(a.key(), false);
    assert_anchor_err(env.send(&[ix], &[&b.kp]), "AccountNotSigner");
}

#[test]
fn too_many_open_orders() {
    let (mut env, a, _) = env2();
    for i in 0..MAX_OPEN_ORDERS as u64 {
        ok(env.place(&a, limit(SideArg::Bid, 100 + i, 1)));
    }
    assert_anchor_err(
        env.place(&a, limit(SideArg::Bid, 50, 1)),
        "TooManyOpenOrders",
    );
    // IOC needs no slot.
    ok(env.place(
        &a,
        with_type(limit(SideArg::Bid, 50, 1), OrderTypeArg::ImmediateOrCancel),
    ));
}

#[test]
fn event_queue_full_then_crank_recovers() {
    let (mut env, a, b) = env2();
    ok(env.place(
        &a,
        limit(SideArg::Ask, 1_000, EVENT_QUEUE_CAPACITY as u64 + 5),
    ));
    let ioc = with_type(
        limit(SideArg::Bid, 1_000, 1),
        OrderTypeArg::ImmediateOrCancel,
    );
    for i in 0..EVENT_QUEUE_CAPACITY {
        let mut o = ioc;
        o.client_order_id = i as u64;
        ok(env.place(&b, o));
    }
    assert_anchor_err(env.place(&b, ioc), "EventQueueFull");
    env.crank();
    ok(env.place(&b, ioc));
    env.crank();
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn cancel_by_id_and_client_id() {
    let (mut env, a, b) = env2();
    let mut o = limit(SideArg::Bid, 1_000, 10);
    o.client_order_id = 777;
    ok(env.place(&a, o));
    ok(env.place(&a, limit(SideArg::Ask, 2_000, 10)));
    let oo = env.open_orders(&a.key());
    let bid_id = oo
        .state
        .slots
        .iter()
        .find(|s| s.used() && s.client_order_id == 777)
        .unwrap()
        .order_id
        .get();

    // Not the owner's order.
    assert_anchor_err(
        env.send(
            &[client::cancel_order(&env.keys, &b.key(), bid_id)],
            &[&b.kp],
        ),
        "OrderNotFound",
    );
    assert_anchor_err(
        env.send(
            &[client::cancel_order(&env.keys, &a.key(), 12345)],
            &[&a.kp],
        ),
        "OrderNotFound",
    );

    ok(env.send(
        &[client::cancel_order(&env.keys, &a.key(), bid_id)],
        &[&a.kp],
    ));
    assert_eq!(best(&env, SideArg::Bid), None);
    assert_eq!(env.open_orders(&a.key()).state.quote_locked, 0);

    let ask_cid = limit(SideArg::Ask, 2_000, 10).client_order_id;
    ok(env.send(
        &[client::cancel_order_by_client_id(
            &env.keys,
            &a.key(),
            ask_cid,
        )],
        &[&a.kp],
    ));
    assert_anchor_err(
        env.send(
            &[client::cancel_order_by_client_id(
                &env.keys,
                &a.key(),
                ask_cid,
            )],
            &[&a.kp],
        ),
        "OrderNotFound",
    );
    let oo = env.open_orders(&a.key());
    assert_eq!((oo.state.base_free, oo.state.quote_free), (BASE, QUOTE));
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn cancel_race_with_pending_fill() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 10)));
    let id = env.open_orders(&a.key()).state.slots[0].order_id.get();
    // Fully filled, event not yet cranked: cancel loses the race cleanly.
    ok(env.place(&b, limit(SideArg::Bid, 1_000, 10)));
    assert_anchor_err(
        env.send(&[client::cancel_order(&env.keys, &a.key(), id)], &[&a.kp]),
        "OrderNotFound",
    );
    env.crank();
    assert_eq!(env.open_orders(&a.key()).state.open_order_count(), 0);

    // Partially filled, then cancelled before the crank.
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 10)));
    let id = env.open_orders(&a.key()).state.slots[0].order_id.get();
    ok(env.place(&b, limit(SideArg::Bid, 1_000, 4)));
    ok(env.send(&[client::cancel_order(&env.keys, &a.key(), id)], &[&a.kp]));
    env.crank();
    let oo = env.open_orders(&a.key());
    assert_eq!(oo.state.base_locked, 0);
    assert_eq!(oo.state.base_free, BASE - 14 * DEFAULT_ARGS.base_lot_size);
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn cancel_all_skips_pending_and_respects_limit() {
    let (mut env, a, b) = env2();
    for i in 0..5 {
        ok(env.place(&a, limit(SideArg::Ask, 1_000 + i, 1)));
    }
    ok(env.place(&b, limit(SideArg::Bid, 1_000, 1))); // fills the 1000 ask
    ok(env.send(&[client::cancel_all(&env.keys, &a.key(), 2)], &[&a.kp]));
    assert_eq!(env.book(SideArg::Ask).tree.len(), 2);
    ok(env.send(&[client::cancel_all(&env.keys, &a.key(), 32)], &[&a.kp]));
    assert!(env.book(SideArg::Ask).tree.is_empty());
    assert_eq!(
        env.open_orders(&a.key()).state.open_order_count(),
        1,
        "pending fill keeps its slot"
    );
    env.crank();
    assert_eq!(env.open_orders(&a.key()).state.open_order_count(), 0);
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn consume_events_requires_accounts_in_order() {
    let mut env = Env::new();
    let m1 = env.trader(BASE, QUOTE);
    let m2 = env.trader(BASE, QUOTE);
    let taker = env.trader(BASE, QUOTE);
    ok(env.place(&m1, limit(SideArg::Ask, 1_000, 1)));
    ok(env.place(&m2, limit(SideArg::Ask, 1_001, 1)));
    ok(env.place(&taker, limit(SideArg::Bid, 1_001, 2)));

    // Nothing supplied: no progress is an error.
    assert_anchor_err(
        env.send(&[client::consume_events(&env.keys, &[], 8)], &[]),
        "MissingOpenOrdersAccount",
    );
    // Only the second maker: the first event blocks, so still no progress.
    let oo2 = env.keys.open_orders(&m2.key());
    assert_anchor_err(
        env.send(&[client::consume_events(&env.keys, &[oo2], 8)], &[]),
        "MissingOpenOrdersAccount",
    );
    // Read-only account is rejected.
    let oo1 = env.keys.open_orders(&m1.key());
    let mut ix = client::consume_events(&env.keys, &[oo1], 8);
    ix.accounts[2].is_writable = false;
    assert_anchor_err(env.send(&[ix], &[]), "AccountNotWritable");
    // First maker only: processes one event and stops.
    ok(env.send(&[client::consume_events(&env.keys, &[oo1], 8)], &[]));
    assert_eq!(env.event_queue().queue.len(), 1);
    // limit = 0 is a no-op error since nothing progresses.
    assert_anchor_err(
        env.send(&[client::consume_events(&env.keys, &[oo2], 0)], &[]),
        "MissingOpenOrdersAccount",
    );
    ok(env.send(&[client::consume_events(&env.keys, &[oo2], 8)], &[]));
    assert!(env.event_queue().queue.is_empty());
    // Empty queue: no-op success.
    ok(env.send(&[client::consume_events(&env.keys, &[], 8)], &[]));
    env.assert_conserved(&[&m1, &m2, &taker]);
}

#[test]
fn consume_events_ignores_accounts_not_named_by_the_event() {
    // Events record the exact open-orders address to credit. Accounts from
    // another market (different PDA) or foreign programs never match, so the
    // crank makes no progress and the queue is untouched.
    let (mut env, a, b) = env2();
    let mut other = Env::new();
    let c = other.trader(BASE, QUOTE);
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 1)));
    ok(env.place(&b, limit(SideArg::Bid, 1_000, 1)));
    let foreign = other.keys.open_orders(&c.key());
    let acct = other.svm.get_account(&foreign).unwrap();
    env.svm.set_account(foreign, acct).unwrap();
    for bogus in [foreign, env.keys.base_vault] {
        let ix = client::consume_events(&env.keys, &[bogus], 8);
        assert_anchor_err(env.send(&[ix], &[]), "MissingOpenOrdersAccount");
    }
    assert_eq!(env.event_queue().queue.len(), 1);
    env.crank();
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn fees_accrue_from_taker_and_maker() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Bid, 12_345, 77)));
    ok(env.place(&b, limit(SideArg::Ask, 12_000, 77)));
    let notional: u64 = 12_345 * 77;
    let taker_fee = (notional * 20).div_ceil(10_000);
    assert_eq!(
        env.market().fees_accrued,
        taker_fee,
        "taker fee at match time"
    );
    env.crank();
    let maker_fee = (notional * 5).div_ceil(10_000);
    assert_eq!(env.market().fees_accrued, taker_fee + maker_fee);
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn max_sweep_event_is_delivered_in_full() {
    // 64 fills would overflow the 10 KB log limit with per-fill log events.
    // The batched self-CPI event carries every fill.
    let mut env = Env::new();
    let makers: Vec<Trader> = (0..2).map(|_| env.trader(BASE, QUOTE)).collect();
    let taker = env.trader(BASE, QUOTE);
    for (m, maker) in makers.iter().enumerate() {
        for i in 0..MAX_OPEN_ORDERS as u64 {
            let mut o = limit(SideArg::Ask, 2_000 + 2 * i + m as u64, 1);
            o.client_order_id = i;
            ok(env.place(maker, o));
        }
    }
    let mut sweep = with_type(
        limit(SideArg::Bid, 3_000, 64),
        OrderTypeArg::ImmediateOrCancel,
    );
    sweep.max_fills = 64;
    let meta = ok(env.place(&taker, sweep));
    assert!(
        meta.compute_units_consumed < 200_000,
        "fits the default CU limit"
    );
    let placed = order_placed(&meta);
    assert_eq!(placed.fills.len(), 64);
    assert_eq!(placed.base_lots_filled, 64);
    let prices: Vec<u64> = placed.fills.iter().map(|f| f.price).collect();
    assert!(prices.windows(2).all(|w| w[0] < w[1]), "best price first");
    assert!(placed.fills.iter().all(|f| f.maker_out));
    let seqs: Vec<u64> = placed.fills.iter().map(|f| f.seq_num).collect();
    assert_eq!(seqs, (seqs[0]..seqs[0] + 64).collect::<Vec<_>>());
    assert!(best(&env, SideArg::Ask).is_none());
}

#[test]
fn removed_orders_are_reported_in_order_placed() {
    let (mut env, a, b) = env2();
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 5)));
    ok(env.place(&b, limit(SideArg::Ask, 1_001, 5)));
    // `a` buys through its own ask: STP cancels it, then fills against `b`.
    let mut bid = limit(SideArg::Bid, 1_001, 5);
    bid.self_trade = SelfTradeArg::CancelResting;
    let placed = order_placed(&ok(env.place(&a, bid)));
    assert_eq!(placed.removed.len(), 1);
    let r = placed.removed[0];
    assert_eq!(r.open_orders, env.keys.open_orders(&a.key()));
    assert_eq!(
        (r.base_lots, r.side, r.reason),
        (5, 1, client::events::cancel_reason::SELF_TRADE)
    );
    assert_eq!(placed.fills.len(), 1);
    assert_eq!(placed.fills[0].maker, env.keys.open_orders(&b.key()));
}

#[test]
fn cancel_all_emits_one_batched_event() {
    let (mut env, a, _) = env2();
    for i in 0..5 {
        ok(env.place(&a, limit(SideArg::Bid, 900 + i, 1)));
    }
    let meta = ok(env.send(&[client::cancel_all(&env.keys, &a.key(), 255)], &[&a.kp]));
    let events = indexed_events(&meta);
    assert_eq!(events.len(), 1);
    let client::events::IndexedEvent::OrdersCancelled(c) = &events[0] else {
        panic!("expected OrdersCancelled, got {events:?}");
    };
    assert_eq!(c.orders.len(), 5);
    assert!(c
        .orders
        .iter()
        .all(|o| o.reason == client::events::cancel_reason::OWNER && o.base_lots == 1));
    // Nothing left to cancel: no event, no CPI.
    let meta = ok(env.send(&[client::cancel_all(&env.keys, &a.key(), 255)], &[&a.kp]));
    assert!(indexed_events(&meta).is_empty());
}

#[test]
fn forged_event_instruction_is_rejected() {
    // Calling the event entry point directly cannot pass the PDA signer check,
    // so a forged "fill" can never appear as this program's event.
    let (mut env, a, _) = env2();
    let mut data = anchor_lang::event::EVENT_IX_TAG_LE.to_vec();
    data.extend(anchor_lang::Event::data(&client::events::OrdersCancelled {
        market: env.keys.market,
        timestamp: 0,
        orders: vec![],
    }));
    let ix = anchor_lang::solana_program::instruction::Instruction {
        program_id: client::PROGRAM_ID,
        accounts: vec![AccountMeta::new_readonly(
            client::event_authority_address(),
            false,
        )],
        data,
    };
    assert_anchor_err(env.send(&[ix], &[&a.kp]), "ConstraintSigner");
}
