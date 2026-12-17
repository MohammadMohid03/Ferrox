//! End-to-end property test against the real program in LiteSVM.
//!
//! Random order flow (all order types and self-trade modes, cancels,
//! withdrawals, partial cranks) must keep, after every full crank:
//! - token vault balances == sum of open-orders balances + accrued fees;
//! - an uncrossed book;
//! - each trader's locked funds == the lock of their resting orders.
//!
//! The engine-level property test in `ferrox-core` runs thousands of cases;
//! this one runs fewer, slower cases through the actual BPF program.

// `TxResult` mirrors LiteSVM's own large error type; boxing it in tests buys nothing.
#![allow(clippy::result_large_err)]

mod common;

use common::*;
use ferrox_client::{self as client, OrderTypeArg, SelfTradeArg, SideArg};
use ferrox_core::matching::best_price;
use ferrox_core::params::MarketParams;
use ferrox_core::units::{BaseLots, OrderId, Side};
use proptest::prelude::*;

const TRADERS: usize = 3;

#[derive(Clone, Debug)]
enum Op {
    Place {
        t: usize,
        bid: bool,
        price: u64,
        lots: u64,
        ty: u8,
        stp: u8,
    },
    Cancel {
        t: usize,
        nth: usize,
    },
    Withdraw {
        t: usize,
        base: u64,
        quote: u64,
    },
    CrankSome,
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            8 => (0..TRADERS, any::<bool>(), 995u64..1_005, 1u64..30, 0u8..4, 0u8..3)
                .prop_map(|(t, bid, price, lots, ty, stp)| Op::Place { t, bid, price, lots, ty, stp }),
            2 => (0..TRADERS, 0usize..32).prop_map(|(t, nth)| Op::Cancel { t, nth }),
            1 => (0..TRADERS, 0u64..20_000_000, 0u64..20_000)
                .prop_map(|(t, base, quote)| Op::Withdraw { t, base, quote }),
            2 => Just(Op::CrankSome),
        ],
        1..40,
    )
}

fn check(env: &Env, traders: &[Trader]) {
    let refs: Vec<&Trader> = traders.iter().collect();
    env.assert_conserved(&refs);
    let bids = env.book(SideArg::Bid);
    let asks = env.book(SideArg::Ask);
    if let (Some(b), Some(a)) = (
        best_price(&bids.tree, Side::Bid),
        best_price(&asks.tree, Side::Ask),
    ) {
        assert!(b < a, "crossed book {b} >= {a}");
    }
    let m = env.market();
    let params = MarketParams {
        base_lot_size: m.base_lot_size,
        quote_tick_size: m.quote_tick_size,
        taker_fee_bps: m.taker_fee_bps,
        maker_fee_bps: m.maker_fee_bps,
    };
    for t in traders {
        let oo_key = env.keys.open_orders(&t.key()).to_bytes();
        let oo = env.open_orders(&t.key());
        let (mut base_locked, mut quote_locked) = (0u64, 0u64);
        for (side, book) in [(Side::Bid, &bids), (Side::Ask, &asks)] {
            for (_, leaf) in book.tree.iter(true).filter(|(_, l)| l.owner == oo_key) {
                let id = OrderId(leaf.key_u128());
                let lock = params
                    .order_lock(side, id.price().unwrap(), BaseLots(leaf.quantity))
                    .unwrap();
                match side {
                    Side::Bid => quote_locked += lock,
                    Side::Ask => base_locked += lock,
                }
            }
        }
        assert_eq!(
            (oo.state.base_locked, oo.state.quote_locked),
            (base_locked, quote_locked)
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    #[test]
    fn on_chain_order_flow_conserves_funds(ops in ops()) {
        let mut env = Env::new();
        let traders: Vec<Trader> = (0..TRADERS).map(|_| env.trader(200_000_000, 200_000)).collect();
        for op in ops {
            match op {
                Op::Place { t, bid, price, lots, ty, stp } => {
                    let mut a = limit(if bid { SideArg::Bid } else { SideArg::Ask }, price, lots);
                    a.order_type = [OrderTypeArg::Limit, OrderTypeArg::PostOnly,
                        OrderTypeArg::ImmediateOrCancel, OrderTypeArg::FillOrKill][ty as usize];
                    a.self_trade = [SelfTradeArg::CancelResting, SelfTradeArg::CancelTaking,
                        SelfTradeArg::AbortTransaction][stp as usize];
                    let _ = env.place(&traders[t], a);
                }
                Op::Cancel { t, nth } => {
                    let oo = env.open_orders(&traders[t].key());
                    let ids: Vec<u128> = oo.state.slots.iter().filter(|s| s.used())
                        .map(|s| s.order_id.get()).collect();
                    if !ids.is_empty() {
                        let id = ids[nth % ids.len()];
                        let ix = client::cancel_order(&env.keys, &traders[t].key(), id);
                        let _ = env.send(&[ix], &[&traders[t].kp]);
                    }
                }
                Op::Withdraw { t, base, quote } => {
                    let tr = &traders[t];
                    let ix = client::withdraw(&env.keys, &tr.key(), &tr.base, &tr.quote, base, quote);
                    let _ = env.send(&[ix], &[&tr.kp]);
                }
                Op::CrankSome => {
                    let eq = env.event_queue();
                    let accts = client::crank_accounts(&eq.queue, 2);
                    let _ = env.send(&[client::consume_events(&env.keys, &accts, 2)], &[]);
                }
            }
        }
        env.crank();
        check(&env, &traders);
    }
}
