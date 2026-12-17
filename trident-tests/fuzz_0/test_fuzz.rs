//! Trident fuzz test for the Ferrox CLOB program.
//!
//! Each iteration builds a fresh market (random valid fees) with three
//! funded traders, then runs a random sequence of flows:
//!
//! - `place_order`: any side, price, size, order type, self-trade mode and
//!   fill limit;
//! - `cancel_order`: your own resting order (must succeed and free its
//!   slot), your own filled order awaiting the crank (must fail with
//!   `OrderNotFound` and keep its slot), someone else's order or a random
//!   id (must fail);
//! - `consume_events`: a crank with a random limit (must consume exactly
//!   `min(limit, queued)` events);
//! - `withdraw`: succeeds exactly when the free balance covers it, and
//!   moves exactly that amount.
//!
//! After every flow: the book is not crossed and every resting order is
//! recorded in its owner's `OpenOrders`. At the end of every iteration the
//! queue is fully cranked, then: vaults == open-orders balances + fees,
//! locked funds == the locks of resting orders, and every used slot is on
//! the book. Any program panic also fails the run
//! (`TRIDENT_EXIT_CODE_MODE=all`).
//!
//! Run with `scripts/fuzz.sh`; replay a failure with
//! `TRIDENT_FUZZ_DEBUG=<seed> scripts/fuzz.sh`.

mod market;

use anchor_lang::prelude::Pubkey as APubkey;
use ferrox_client::{self as client, OrderTypeArg, PlaceOrderArgs, SelfTradeArg, SideArg};
use ferrox_core::matching::best_price;
use ferrox_core::units::{BaseLots, OrderId, Side};
use market::*;
use trident_fuzz::fuzzing::*;
use trident_fuzz::{invariant, invariant_eq};

/// Expected outcome of a cancel.
enum Expect {
    Cancelled,
    NotFound,
    Rejected,
}

/// Per-iteration state.
#[derive(Default)]
struct AccountAddresses {
    env: Option<Env>,
}

#[derive(FuzzTestMethods)]
struct FuzzTest {
    trident: Trident,
    fuzz_accounts: AccountAddresses,
}

#[flow_executor]
impl FuzzTest {
    fn new() -> Self {
        Self {
            trident: Trident::default(),
            fuzz_accounts: AccountAddresses::default(),
        }
    }

    #[init]
    fn start(&mut self) {
        self.fuzz_accounts.env = Some(setup(&mut self.trident));
    }

    fn env(&self) -> Env {
        match &self.fuzz_accounts.env {
            Some(e) => e.clone(),
            None => unreachable!("init runs before every flow"),
        }
    }

    fn trader(&mut self, env: &Env) -> Trader {
        env.traders[self.trident.random_from_range(0..env.traders.len())]
    }

    #[flow]
    fn place_order(&mut self) {
        let env = self.env();
        let tr = self.trader(&env);
        let r = &mut self.trident;
        let side = if r.random_bool() {
            SideArg::Bid
        } else {
            SideArg::Ask
        };
        // Mostly near 1.000 so orders cross; sometimes anywhere.
        let limit_price = if r.random_from_range(0..10) == 0 {
            r.random_from_range(1..=u64::from(u32::MAX))
        } else {
            r.random_from_range(990..=1_010)
        };
        let args = PlaceOrderArgs {
            side,
            limit_price,
            max_base_lots: r.random_from_range(1..=40),
            order_type: [
                OrderTypeArg::Limit,
                OrderTypeArg::PostOnly,
                OrderTypeArg::ImmediateOrCancel,
                OrderTypeArg::FillOrKill,
            ][r.random_from_range(0..4)],
            self_trade: [
                SelfTradeArg::CancelResting,
                SelfTradeArg::CancelTaking,
                SelfTradeArg::AbortTransaction,
            ][r.random_from_range(0..3)],
            client_order_id: r.random_from_range(0..u64::MAX),
            max_fills: r.random_from_range(0..=16),
        };
        let _ = self.trident.process_transaction(
            &[ix(client::place_order(&env.keys, &tr.owner, args))],
            Some("place_order"),
        );
        self.check_always(&env);
    }

    #[flow]
    fn cancel_order(&mut self) {
        let env = self.env();
        let tr = self.trader(&env);
        let slots = slot_ids(&open_orders(&self.trident, &env, &tr.owner));
        // A fully filled maker order leaves the book at once but keeps its
        // slot until the crank settles it.
        let (resting, awaiting_crank): (Vec<u128>, Vec<u128>) =
            slots.iter().partition(|&&id| self.on_book(&env, id));
        let others: Vec<u128> = env
            .traders
            .iter()
            .filter(|o| o.owner != tr.owner)
            .flat_map(|o| slot_ids(&open_orders(&self.trident, &env, &o.owner)))
            .filter(|id| !slots.contains(id))
            .collect();
        let pick = |r: &mut Trident, v: &[u128]| v[r.random_from_range(0..v.len())];
        let (id, expect) = match self.trident.random_from_range(0..4) {
            0 | 1 if !resting.is_empty() => (pick(&mut self.trident, &resting), Expect::Cancelled),
            2 if !awaiting_crank.is_empty() => {
                (pick(&mut self.trident, &awaiting_crank), Expect::NotFound)
            }
            3 if !others.is_empty() => (pick(&mut self.trident, &others), Expect::Rejected),
            _ => {
                let id: u128 = self.trident.random_from_range(0..u128::MAX);
                if slots.contains(&id) {
                    return;
                }
                (id, Expect::Rejected)
            }
        };
        let r = self.trident.process_transaction(
            &[ix(client::cancel_order(&env.keys, &tr.owner, id))],
            Some("cancel_order"),
        );
        match expect {
            Expect::Cancelled => {
                invariant!(
                    r.is_success(),
                    "cancelling own resting order {id} failed: {:?}\n{}",
                    r.status(),
                    r.logs()
                );
                let after = slot_ids(&open_orders(&self.trident, &env, &tr.owner));
                invariant!(
                    !after.contains(&id),
                    "slot of cancelled order {id} still used"
                );
                invariant!(
                    !self.on_book(&env, id),
                    "cancelled order {id} still on the book"
                );
            }
            Expect::NotFound => {
                invariant!(
                    r.logs().contains("OrderNotFound"),
                    "cancel of filled order {id} awaiting the crank: {:?}",
                    r.status()
                );
                let after = slot_ids(&open_orders(&self.trident, &env, &tr.owner));
                invariant!(
                    after.contains(&id),
                    "slot of order {id} awaiting the crank was freed by a failed cancel"
                );
            }
            Expect::Rejected => {
                invariant!(
                    !r.is_success(),
                    "cancelling an order we do not own ({id}) succeeded"
                );
            }
        }
        self.check_always(&env);
    }

    #[flow]
    fn consume_events(&mut self) {
        let env = self.env();
        let before = event_queue(&self.trident, &env).queue.len();
        let limit: usize = self.trident.random_from_range(1..=16);
        let eq = event_queue(&self.trident, &env);
        let accounts = client::crank_accounts(&eq.queue, limit);
        let r = self.trident.process_transaction(
            &[ix(client::consume_events(
                &env.keys,
                &accounts,
                u16::try_from(limit).unwrap_or(16),
            ))],
            Some("consume_events"),
        );
        if before > 0 {
            invariant!(
                r.is_success(),
                "crank failed with {before} queued: {:?}\n{}",
                r.status(),
                r.logs()
            );
            let after = event_queue(&self.trident, &env).queue.len();
            invariant_eq!(
                after,
                before - before.min(limit),
                "crank consumed the wrong number of events"
            );
        }
        self.check_always(&env);
    }

    #[flow]
    fn withdraw(&mut self) {
        let env = self.env();
        let tr = self.trader(&env);
        let oo = open_orders(&self.trident, &env, &tr.owner);
        let (base_free, quote_free) = (oo.state.base_free, oo.state.quote_free);
        let base: u64 = self
            .trident
            .random_from_range(0..=base_free.saturating_mul(2).max(1));
        let quote: u64 = self
            .trident
            .random_from_range(0..=quote_free.saturating_mul(2).max(1));
        if base == 0 && quote == 0 {
            return;
        }
        let (wb, wq) = (
            token_balance(&self.trident, &tr.base),
            token_balance(&self.trident, &tr.quote),
        );
        let r = self.trident.process_transaction(
            &[ix(client::withdraw(
                &env.keys, &tr.owner, &tr.base, &tr.quote, base, quote,
            ))],
            Some("withdraw"),
        );
        if base <= base_free && quote <= quote_free {
            invariant!(
                r.is_success(),
                "covered withdraw failed: {:?}\n{}",
                r.status(),
                r.logs()
            );
            invariant_eq!(token_balance(&self.trident, &tr.base), wb + base);
            invariant_eq!(token_balance(&self.trident, &tr.quote), wq + quote);
        } else {
            invariant!(
                !r.is_success(),
                "withdraw beyond the free balance succeeded"
            );
        }
        self.check_always(&env);
    }

    #[end]
    fn end(&mut self) {
        let env = self.env();
        for _ in 0..256 {
            let eq = event_queue(&self.trident, &env);
            if eq.queue.is_empty() {
                break;
            }
            let accounts = client::crank_accounts(&eq.queue, 16);
            must(
                &mut self.trident,
                &[ix(client::consume_events(&env.keys, &accounts, 16))],
                "final crank",
            );
        }
        invariant!(
            event_queue(&self.trident, &env).queue.is_empty(),
            "queue did not drain"
        );
        self.check_settled(&env);
    }
}

impl FuzzTest {
    fn on_book(&self, env: &Env, id: u128) -> bool {
        [env.keys.bids, env.keys.asks].iter().any(|k| {
            book(&self.trident, k)
                .tree
                .iter(true)
                .any(|(_, l)| l.key_u128() == id)
        })
    }

    /// Holds after any instruction, settled or not.
    fn check_always(&self, env: &Env) {
        let bids = book(&self.trident, &env.keys.bids);
        let asks = book(&self.trident, &env.keys.asks);
        if let (Some(b), Some(a)) = (
            best_price(&bids.tree, Side::Bid),
            best_price(&asks.tree, Side::Ask),
        ) {
            invariant!(b < a, "crossed book: bid {b} >= ask {a}");
        }
        let owners: Vec<(APubkey, Vec<u128>)> = env
            .traders
            .iter()
            .map(|tr| {
                (
                    env.keys.open_orders(&tr.owner),
                    slot_ids(&open_orders(&self.trident, env, &tr.owner)),
                )
            })
            .collect();
        for tree in [&bids.tree, &asks.tree] {
            for (_, leaf) in tree.iter(true) {
                let owner = APubkey::new_from_array(leaf.owner);
                let slots = owners.iter().find(|(k, _)| *k == owner);
                invariant!(
                    slots.is_some(),
                    "resting order owned by unknown account {owner}"
                );
                let id = leaf.key_u128();
                invariant!(
                    slots.is_some_and(|(_, ids)| ids.contains(&id)),
                    "resting order {id} missing from its owner's slots"
                );
            }
        }
    }

    /// Holds once the event queue is empty.
    fn check_settled(&self, env: &Env) {
        let m = market(&self.trident, env);
        let params = m.params();
        let bids = book(&self.trident, &env.keys.bids);
        let asks = book(&self.trident, &env.keys.asks);
        let (mut base, mut quote) = (0u64, 0u64);
        for tr in &env.traders {
            let oo_key = env.keys.open_orders(&tr.owner);
            let oo = open_orders(&self.trident, env, &tr.owner);
            base += oo.state.base_free + oo.state.base_locked;
            quote += oo.state.quote_free + oo.state.quote_locked;
            let (mut base_locked, mut quote_locked) = (0u64, 0u64);
            for (side, b) in [(Side::Bid, &bids), (Side::Ask, &asks)] {
                for (_, leaf) in b
                    .tree
                    .iter(true)
                    .filter(|(_, l)| l.owner == oo_key.to_bytes())
                {
                    let price = OrderId(leaf.key_u128()).price();
                    invariant!(price.is_ok(), "resting order with zero price");
                    let lock =
                        price.and_then(|p| params.order_lock(side, p, BaseLots(leaf.quantity)));
                    invariant!(lock.is_ok(), "lock overflow");
                    match side {
                        Side::Bid => quote_locked += lock.unwrap_or(0),
                        Side::Ask => base_locked += lock.unwrap_or(0),
                    }
                }
            }
            invariant_eq!(
                (oo.state.base_locked, oo.state.quote_locked),
                (base_locked, quote_locked),
                "locked funds of {} differ from its resting orders",
                tr.owner
            );
            for id in slot_ids(&oo) {
                invariant!(
                    self.on_book(env, id),
                    "slot {id} used but not on the book after a full crank"
                );
            }
        }
        let vb = token_balance(&self.trident, &m.base_vault);
        let vq = token_balance(&self.trident, &m.quote_vault);
        invariant_eq!(vb, base, "base vault != sum of open-orders balances");
        invariant_eq!(
            vq,
            quote + m.fees_accrued,
            "quote vault != open-orders balances + fees"
        );
    }
}

fn main() {
    let iterations = std::env::var("FERROX_FUZZ_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    let flows = std::env::var("FERROX_FUZZ_FLOWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    FuzzTest::fuzz(iterations, flows);
}
