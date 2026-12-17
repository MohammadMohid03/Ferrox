//! Criterion benchmarks for the off-chain matching engine and book math.
//!
//! ```text
//! cargo bench -p ferrox-core
//! ```
//!
//! These measure the native build of the exact code the program runs
//! on-chain. On-chain costs are compute units; see `scripts/cu-report.sh`.

// Benchmark setup: values are fixed and valid, a failure is a bench bug.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion, Throughput};
use ferrox_core::critbit::{CritbitTree, LeafNode, MAX_ORDERS_PER_SIDE};
use ferrox_core::events::{EventQueue, FillEvent};
use ferrox_core::matching::{
    best_price, cancel_order, match_order, NewOrder, OrderType, SelfTradeBehavior, TakerInfo,
};
use ferrox_core::params::{fee_ceil, MarketParams};
use ferrox_core::units::{BaseLots, OrderId, PriceTicks, Side};

const MAKER: [u8; 32] = [1; 32];
const TAKER: [u8; 32] = [2; 32];
const PARAMS: MarketParams = MarketParams {
    base_lot_size: 1_000_000,
    quote_tick_size: 1,
    taker_fee_bps: 20,
    maker_fee_bps: 5,
};

fn ticks(p: u64) -> PriceTicks {
    PriceTicks::new(p).unwrap()
}

/// A book side with `n` one-lot orders from `MAKER`, at consecutive prices
/// from `start` (asks go up, bids go down).
fn side_with(side: Side, n: usize, start: u64) -> Box<CritbitTree> {
    let mut tree: Box<CritbitTree> = bytemuck::zeroed_box();
    for i in 0..n as u64 {
        let price = match side {
            Side::Ask => start + i,
            Side::Bid => start - i,
        };
        let id = OrderId::new(side, ticks(price), i + 1);
        tree.insert(LeafNode::new(id.0, MAKER, 1, i, 0)).unwrap();
    }
    tree
}

fn taker(seq: u64) -> TakerInfo {
    TakerInfo {
        owner: TAKER,
        free_balance: u64::MAX / 4,
        has_free_slot: true,
        order_seq: seq,
        timestamp: 0,
    }
}

fn order(side: Side, price: u64, lots: u64, max_fills: u16) -> NewOrder {
    NewOrder {
        side,
        limit_price: ticks(price),
        max_base_lots: BaseLots(lots),
        order_type: OrderType::Limit,
        self_trade: SelfTradeBehavior::CancelResting,
        client_order_id: 7,
        max_fills,
    }
}

fn critbit(c: &mut Criterion) {
    let mut g = c.benchmark_group("critbit");
    for n in [16, 128, MAX_ORDERS_PER_SIDE - 1] {
        let mut tree = side_with(Side::Ask, n, 1_000);
        // A key that lands in the middle of the existing ones.
        let key = OrderId::new(Side::Ask, ticks(1_000 + n as u64 / 2), 1_000_000).0;
        g.bench_with_input(BenchmarkId::new("insert_remove", n), &n, |b, _| {
            b.iter(|| {
                tree.insert(LeafNode::new(black_box(key), MAKER, 1, 0, 0))
                    .unwrap();
                tree.remove(black_box(key)).unwrap();
            });
        });
        let probe = OrderId::new(Side::Ask, ticks(1_000 + n as u64 / 2), n as u64 / 2 + 1).0;
        g.bench_with_input(BenchmarkId::new("find", n), &n, |b, _| {
            b.iter(|| tree.find(black_box(probe)).unwrap());
        });
        g.bench_with_input(BenchmarkId::new("best_price", n), &n, |b, _| {
            b.iter(|| best_price(black_box(&tree), Side::Ask).unwrap());
        });
    }
    g.finish();
}

fn matching(c: &mut Criterion) {
    let mut g = c.benchmark_group("matching");

    // Post a non-crossing bid into a book with `n` asks, then cancel it.
    for n in [0, 128, MAX_ORDERS_PER_SIDE - 1] {
        let mut bids: Box<CritbitTree> = bytemuck::zeroed_box();
        let mut asks = side_with(Side::Ask, n, 1_000);
        let mut queue: Box<EventQueue> = bytemuck::zeroed_box();
        let ord = order(Side::Bid, 990, 10, 16);
        let mut seq = 1_000_000;
        g.bench_with_input(BenchmarkId::new("post_then_cancel", n), &n, |b, _| {
            b.iter(|| {
                seq += 1;
                let out = match_order(
                    &mut bids,
                    &mut asks,
                    &mut queue,
                    &PARAMS,
                    black_box(&ord),
                    &taker(seq),
                )
                .unwrap();
                let id = out.posted.unwrap().order_id;
                cancel_order(&mut bids, id, &TAKER).unwrap();
            });
        });
    }

    // Take `k` one-lot levels. The book and queue are rebuilt outside the
    // timed section.
    for k in [1u16, 16, 64] {
        let asks = side_with(Side::Ask, 128, 1_000);
        let bids: Box<CritbitTree> = bytemuck::zeroed_box();
        let queue: Box<EventQueue> = bytemuck::zeroed_box();
        let ord = order(Side::Bid, 1_000 + u64::from(k) - 1, u64::from(k), k);
        g.throughput(Throughput::Elements(u64::from(k)));
        g.bench_with_input(BenchmarkId::new("take_fills", k), &k, |b, _| {
            b.iter_batched_ref(
                || (bids.clone(), asks.clone(), queue.clone()),
                |(bids, asks, queue)| {
                    let out = match_order(bids, asks, queue, &PARAMS, black_box(&ord), &taker(9))
                        .unwrap();
                    assert_eq!(out.fills, k);
                },
                BatchSize::LargeInput,
            );
        });
    }
    g.finish();
}

fn math(c: &mut Criterion) {
    let mut g = c.benchmark_group("math");
    g.bench_function("bid_lock", |b| {
        b.iter(|| {
            PARAMS
                .bid_lock(black_box(ticks(57_120)), black_box(BaseLots(1_234)))
                .unwrap()
        });
    });
    g.bench_function("fee_ceil", |b| {
        b.iter(|| fee_ceil(black_box(123_456_789), black_box(20)).unwrap());
    });
    g.bench_function("order_id", |b| {
        b.iter(|| {
            OrderId::new(Side::Bid, black_box(ticks(57_120)), black_box(42))
                .price()
                .unwrap()
        });
    });
    g.finish();
}

fn events(c: &mut Criterion) {
    let mut g = c.benchmark_group("events");
    let mut queue: Box<EventQueue> = bytemuck::zeroed_box();
    let fill = FillEvent::new(
        Side::Bid,
        false,
        0,
        MAKER,
        TAKER,
        1u128 << 64,
        1,
        2,
        1_000,
        1,
        2,
    );
    g.bench_function("push_pop", |b| {
        b.iter(|| {
            queue.push(black_box(fill)).unwrap();
            queue.pop_front().unwrap()
        });
    });
    g.finish();
}

criterion_group!(benches, critbit, matching, math, events);
criterion_main!(benches);
