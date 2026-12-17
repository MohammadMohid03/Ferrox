//! An in-memory market that drives the engine exactly the way the on-chain
//! program does, used by the scenario and property tests.

#![allow(dead_code)]

use ferrox_core::critbit::CritbitTree;
use ferrox_core::events::{Event, EventQueue};
use ferrox_core::matching::{
    best_price, cancel_order, match_order, MatchOutcome, NewOrder, OrderType, SelfTradeBehavior,
    TakerInfo,
};
use ferrox_core::open_orders::OpenOrdersState;
use ferrox_core::params::MarketParams;
use ferrox_core::units::{BaseLots, OrderId, PriceTicks, Side};
use ferrox_core::{CoreError, CoreResult};

pub struct Sim {
    pub params: MarketParams,
    pub bids: Box<CritbitTree>,
    pub asks: Box<CritbitTree>,
    pub queue: Box<EventQueue>,
    pub users: Vec<OpenOrdersState>,
    pub fees: u64,
    pub seq: u64,
    pub deposited_base: u64,
    pub deposited_quote: u64,
    pub withdrawn_base: u64,
    pub withdrawn_quote: u64,
    pub clock: u64,
}

pub fn key(user: usize) -> [u8; 32] {
    let mut k = [0u8; 32];
    k[0] = u8::try_from(user + 1).unwrap();
    k
}

pub fn params() -> MarketParams {
    MarketParams {
        base_lot_size: 100,
        quote_tick_size: 7,
        taker_fee_bps: 25,
        maker_fee_bps: 9,
    }
}

impl Sim {
    pub fn new(params: MarketParams, users: usize) -> Self {
        params.validate().unwrap();
        Self {
            params,
            bids: bytemuck::zeroed_box(),
            asks: bytemuck::zeroed_box(),
            queue: bytemuck::zeroed_box(),
            users: vec![bytemuck::Zeroable::zeroed(); users],
            fees: 0,
            seq: 0,
            deposited_base: 0,
            deposited_quote: 0,
            withdrawn_base: 0,
            withdrawn_quote: 0,
            clock: 1_700_000_000,
        }
    }

    pub fn deposit(&mut self, user: usize, base: u64, quote: u64) {
        self.users[user].deposit(base, quote).unwrap();
        self.deposited_base += base;
        self.deposited_quote += quote;
    }

    pub fn withdraw(&mut self, user: usize, base: u64, quote: u64) -> CoreResult<()> {
        self.users[user].withdraw(base, quote)?;
        self.withdrawn_base += base;
        self.withdrawn_quote += quote;
        Ok(())
    }

    /// Mirrors the program's `place_order` handler.
    pub fn place(&mut self, user: usize, order: &NewOrder) -> CoreResult<MatchOutcome> {
        self.clock += 1;
        let slot = self.users[user].find_free_slot();
        let taker = TakerInfo {
            owner: key(user),
            free_balance: self.users[user].free_for(order.side),
            has_free_slot: slot.is_some(),
            order_seq: self.seq,
            timestamp: self.clock,
        };
        let outcome = match_order(
            &mut self.bids,
            &mut self.asks,
            &mut self.queue,
            &self.params,
            order,
            &taker,
        )?;
        self.users[user].apply_taker(&self.params, order.side, &outcome, slot)?;
        self.fees += outcome.taker_fee;
        self.seq += 1;
        Ok(outcome)
    }

    /// Mirrors the program's `cancel_order` handler.
    pub fn cancel(&mut self, user: usize, order_id: OrderId) -> CoreResult<()> {
        let oo = &self.users[user];
        let slot = oo
            .slot_by_order_id(order_id)
            .ok_or(CoreError::OrderNotFound)?;
        let side = oo.slots[slot].side()?;
        let tree = match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        };
        let leaf = cancel_order(tree, order_id, &key(user))?;
        self.users[user].apply_cancel(&self.params, side, order_id, BaseLots(leaf.quantity))
    }

    /// Mirrors `consume_events` with every account supplied.
    pub fn crank(&mut self) {
        while let Ok(ev) = self.queue.pop_front() {
            let owner = ev.affected_owner().unwrap();
            let user = usize::from(owner[0]) - 1;
            match ev.decode().unwrap() {
                Event::Fill(f) => {
                    self.fees += self.users[user].apply_maker_fill(&self.params, f).unwrap();
                }
                Event::Out(o) => self.users[user].apply_out(&self.params, o).unwrap(),
            }
        }
    }

    pub fn best_bid(&self) -> Option<u64> {
        best_price(&self.bids, Side::Bid)
    }

    pub fn best_ask(&self) -> Option<u64> {
        best_price(&self.asks, Side::Ask)
    }

    pub fn assert_not_crossed(&self) {
        if let (Some(b), Some(a)) = (self.best_bid(), self.best_ask()) {
            assert!(b < a, "crossed book: bid {b} >= ask {a}");
        }
    }

    /// Full invariant check; the queue must be drained first.
    pub fn assert_invariants(&self) {
        assert!(self.queue.is_empty(), "crank before checking invariants");
        self.bids.check_invariants().unwrap();
        self.asks.check_invariants().unwrap();
        self.assert_not_crossed();

        let (mut base, mut quote) = (0u128, 0u128);
        for oo in &self.users {
            base += u128::from(oo.base_free) + u128::from(oo.base_locked);
            quote += u128::from(oo.quote_free) + u128::from(oo.quote_locked);
        }
        quote += u128::from(self.fees);
        assert_eq!(
            base,
            u128::from(self.deposited_base - self.withdrawn_base),
            "base not conserved"
        );
        assert_eq!(
            quote,
            u128::from(self.deposited_quote - self.withdrawn_quote),
            "quote not conserved"
        );

        for (u, oo) in self.users.iter().enumerate() {
            let mut base_locked = 0u64;
            let mut quote_locked = 0u64;
            let mut resting = 0usize;
            for (side, tree) in [(Side::Bid, &self.bids), (Side::Ask, &self.asks)] {
                for (_, leaf) in tree.iter(true).filter(|(_, l)| l.owner == key(u)) {
                    resting += 1;
                    let id = OrderId(leaf.key_u128());
                    let slot = oo.slot_by_order_id(id).expect("resting order has a slot");
                    assert_eq!(oo.slots[slot].side().unwrap(), side);
                    let lock = self
                        .params
                        .order_lock(side, id.price().unwrap(), BaseLots(leaf.quantity))
                        .unwrap();
                    match side {
                        Side::Bid => quote_locked += lock,
                        Side::Ask => base_locked += lock,
                    }
                }
            }
            assert_eq!(oo.base_locked, base_locked, "user {u} base_locked");
            assert_eq!(oo.quote_locked, quote_locked, "user {u} quote_locked");
            assert_eq!(oo.open_order_count(), resting, "user {u} slot count");
        }
    }
}

pub fn order(side: Side, price: u64, qty: u64, order_type: OrderType) -> NewOrder {
    NewOrder {
        side,
        limit_price: PriceTicks::new(price).unwrap(),
        max_base_lots: BaseLots(qty),
        order_type,
        self_trade: SelfTradeBehavior::CancelResting,
        client_order_id: price * 1_000 + qty,
        max_fills: 16,
    }
}
