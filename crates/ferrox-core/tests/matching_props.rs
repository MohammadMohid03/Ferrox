//! Property tests: random order flow must preserve the engine's invariants.
//!
//! Checked after every operation:
//! - the book is never crossed;
//! - a failed operation changes nothing (atomicity).
//!
//! Checked whenever the event queue is drained:
//! - base and quote are conserved (user balances + fees == net deposits);
//! - each user's locked funds equal the lock of their resting orders;
//! - order slots match resting orders one-to-one;
//! - both crit-bit trees are structurally valid.

mod common;

use common::{order, Sim};
use ferrox_core::matching::{OrderType, SelfTradeBehavior, MAX_FILLS_LIMIT};
use ferrox_core::params::MarketParams;
use ferrox_core::units::{OrderId, Side};
use proptest::prelude::*;

const USERS: usize = 4;

#[derive(Clone, Debug)]
enum Op {
    Place {
        user: usize,
        side: Side,
        price: u64,
        qty: u64,
        order_type: OrderType,
        stp: SelfTradeBehavior,
        max_fills: u16,
    },
    CancelNth {
        user: usize,
        nth: usize,
    },
    Withdraw {
        user: usize,
        base: u64,
        quote: u64,
    },
    Crank,
}

fn op_strategy() -> impl Strategy<Value = Op> {
    let place = (
        0..USERS,
        prop_oneof![Just(Side::Bid), Just(Side::Ask)],
        90u64..110,
        1u64..40,
        prop_oneof![
            4 => Just(OrderType::Limit),
            1 => Just(OrderType::PostOnly),
            2 => Just(OrderType::ImmediateOrCancel),
            1 => Just(OrderType::FillOrKill),
        ],
        prop_oneof![
            Just(SelfTradeBehavior::CancelResting),
            Just(SelfTradeBehavior::CancelTaking),
            Just(SelfTradeBehavior::AbortTransaction),
        ],
        prop_oneof![3 => Just(MAX_FILLS_LIMIT), 1 => 1u16..4],
    )
        .prop_map(
            |(user, side, price, qty, order_type, stp, max_fills)| Op::Place {
                user,
                side,
                price,
                qty,
                order_type,
                stp,
                max_fills,
            },
        );
    prop_oneof![
        10 => place,
        3 => (0..USERS, 0usize..32).prop_map(|(user, nth)| Op::CancelNth { user, nth }),
        1 => (0..USERS, 0u64..5_000, 0u64..50_000)
            .prop_map(|(user, base, quote)| Op::Withdraw { user, base, quote }),
        2 => Just(Op::Crank),
    ]
}

fn params_strategy() -> impl Strategy<Value = MarketParams> {
    (1u64..1_000, 1u64..50, 0u16..=1_000).prop_flat_map(|(lot, tick, taker)| {
        (0..=taker).prop_map(move |maker| MarketParams {
            base_lot_size: lot,
            quote_tick_size: tick,
            taker_fee_bps: taker,
            maker_fee_bps: maker,
        })
    })
}

/// Snapshot of all engine state, for atomicity checks.
fn snapshot(s: &Sim) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(bytemuck::bytes_of(&*s.bids));
    v.extend_from_slice(bytemuck::bytes_of(&*s.asks));
    v.extend_from_slice(bytemuck::bytes_of(&*s.queue));
    for u in &s.users {
        v.extend_from_slice(bytemuck::bytes_of(u));
    }
    v
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn random_order_flow_keeps_invariants(
        params in params_strategy(),
        funds in prop::collection::vec((0u64..2_000_000, 0u64..20_000_000), USERS),
        ops in prop::collection::vec(op_strategy(), 1..150),
    ) {
        let mut s = Sim::new(params, USERS);
        for (u, (base, quote)) in funds.into_iter().enumerate() {
            s.deposit(u, base, quote);
        }
        for op in ops {
            match op {
                Op::Place { user, side, price, qty, order_type, stp, max_fills } => {
                    let mut o = order(side, price, qty, order_type);
                    o.self_trade = stp;
                    o.max_fills = max_fills;
                    let before = snapshot(&s);
                    if s.place(user, &o).is_err() {
                        prop_assert_eq!(before, snapshot(&s), "failed place mutated state");
                    }
                }
                Op::CancelNth { user, nth } => {
                    let ids: Vec<OrderId> = s.users[user]
                        .slots
                        .iter()
                        .filter(|sl| sl.used())
                        .map(|sl| OrderId::from(sl.order_id))
                        .collect();
                    if let Some(id) = ids.get(nth % ids.len().max(1)).copied() {
                        let before = snapshot(&s);
                        if s.cancel(user, id).is_err() {
                            prop_assert_eq!(before, snapshot(&s), "failed cancel mutated state");
                        }
                    }
                }
                Op::Withdraw { user, base, quote } => {
                    let before = snapshot(&s);
                    if s.withdraw(user, base, quote).is_err() {
                        prop_assert_eq!(before, snapshot(&s), "failed withdraw mutated state");
                    }
                }
                Op::Crank => {
                    s.crank();
                    s.assert_invariants();
                }
            }
            s.assert_not_crossed();
        }
        s.crank();
        s.assert_invariants();

        // Cancelling everything returns every locked atom to free balances.
        for user in 0..USERS {
            let ids: Vec<OrderId> = s.users[user]
                .slots
                .iter()
                .filter(|sl| sl.used())
                .map(|sl| OrderId::from(sl.order_id))
                .collect();
            for id in ids {
                s.cancel(user, id).unwrap();
            }
            prop_assert_eq!(s.users[user].base_locked, 0);
            prop_assert_eq!(s.users[user].quote_locked, 0);
        }
        prop_assert!(s.bids.is_empty() && s.asks.is_empty());
        s.assert_invariants();
    }
}
