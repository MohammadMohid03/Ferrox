//! Per-user, per-market balances and order slots.
//!
//! Every balance change the program makes goes through these methods, so the
//! same code is exercised by the on-chain program and by the off-chain
//! property tests.
//!
//! Balances are split into *free* (withdrawable / usable for new orders) and
//! *locked* (backing resting orders). Once the event queue is drained,
//! `base_locked` equals the base backing this user's resting asks and
//! `quote_locked` equals [`MarketParams::bid_lock`] summed over resting bids.

use bytemuck::{Pod, Zeroable};

use crate::error::{CoreError, CoreResult};
use crate::events::{FillEvent, OutEvent};
use crate::matching::MatchOutcome;
use crate::params::MarketParams;
use crate::units::{BaseLots, OrderId, PodU128, PriceTicks, Side};

/// Maximum simultaneously resting orders per user per market.
pub const MAX_OPEN_ORDERS: usize = 32;

/// One resting order owned by the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct OrderSlot {
    /// Order id on the book.
    pub order_id: PodU128,
    /// Client-supplied id.
    pub client_order_id: u64,
    /// [`Side`] as `u8`.
    pub side: u8,
    /// 1 when the slot is in use.
    pub is_used: u8,
    _pad: [u8; 6],
}

impl OrderSlot {
    /// `true` when the slot holds an order.
    #[must_use]
    pub fn used(&self) -> bool {
        self.is_used != 0
    }

    /// The slot's side.
    pub fn side(&self) -> CoreResult<Side> {
        Side::try_from_u8(self.side)
    }
}

/// Balances and order slots of one user on one market.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct OpenOrdersState {
    /// Base atoms available to withdraw or sell.
    pub base_free: u64,
    /// Base atoms backing resting asks.
    pub base_locked: u64,
    /// Quote atoms available to withdraw or buy with.
    pub quote_free: u64,
    /// Quote atoms backing resting bids (notional + maker fee).
    pub quote_locked: u64,
    /// Order slots.
    pub slots: [OrderSlot; MAX_OPEN_ORDERS],
}

fn add(a: u64, b: u64) -> CoreResult<u64> {
    a.checked_add(b).ok_or(CoreError::Overflow)
}

fn sub_funds(a: u64, b: u64) -> CoreResult<u64> {
    a.checked_sub(b).ok_or(CoreError::InsufficientFunds)
}

fn sub_locked(a: u64, b: u64) -> CoreResult<u64> {
    // Locked balances are fully determined by resting orders; going negative
    // means the accounting is broken, not that the user lacks funds.
    a.checked_sub(b).ok_or(CoreError::InvariantViolation)
}

impl OpenOrdersState {
    /// Free balance of the asset an order of `side` pays with.
    #[must_use]
    pub fn free_for(&self, side: Side) -> u64 {
        match side {
            Side::Bid => self.quote_free,
            Side::Ask => self.base_free,
        }
    }

    /// Number of resting orders.
    #[must_use]
    pub fn open_order_count(&self) -> usize {
        self.slots.iter().filter(|s| s.used()).count()
    }

    /// Credits a deposit to the free balances.
    pub fn deposit(&mut self, base: u64, quote: u64) -> CoreResult<()> {
        let base_free = add(self.base_free, base)?;
        let quote_free = add(self.quote_free, quote)?;
        self.base_free = base_free;
        self.quote_free = quote_free;
        Ok(())
    }

    /// Debits a withdrawal from the free balances.
    pub fn withdraw(&mut self, base: u64, quote: u64) -> CoreResult<()> {
        let base_free = sub_funds(self.base_free, base)?;
        let quote_free = sub_funds(self.quote_free, quote)?;
        self.base_free = base_free;
        self.quote_free = quote_free;
        Ok(())
    }

    /// Index of a free slot.
    #[must_use]
    pub fn find_free_slot(&self) -> Option<usize> {
        self.slots.iter().position(|s| !s.used())
    }

    /// Slot holding `order_id`.
    #[must_use]
    pub fn slot_by_order_id(&self, order_id: OrderId) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.used() && OrderId::from(s.order_id) == order_id)
    }

    /// Slot holding the first order with `client_order_id`.
    #[must_use]
    pub fn slot_by_client_id(&self, client_order_id: u64) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.used() && s.client_order_id == client_order_id)
    }

    fn free_slot_of(&mut self, order_id: OrderId) -> CoreResult<()> {
        let idx = self
            .slot_by_order_id(order_id)
            .ok_or(CoreError::InvariantViolation)?;
        self.slots[idx] = OrderSlot::default();
        Ok(())
    }

    fn release_lock(&mut self, side: Side, amount: u64) -> CoreResult<()> {
        match side {
            Side::Bid => {
                self.quote_locked = sub_locked(self.quote_locked, amount)?;
                self.quote_free = add(self.quote_free, amount)?;
            }
            Side::Ask => {
                self.base_locked = sub_locked(self.base_locked, amount)?;
                self.base_free = add(self.base_free, amount)?;
            }
        }
        Ok(())
    }

    /// Applies the taker side of a match.
    ///
    /// Debits `outcome.taker_cost` from the paying asset, credits what was
    /// bought, locks the posted remainder and records it in `slot`.
    ///
    /// The values in `outcome` were computed against this account's free
    /// balance by [`crate::matching::match_order`], so this cannot fail on a
    /// consistent state.
    pub fn apply_taker(
        &mut self,
        params: &MarketParams,
        side: Side,
        outcome: &MatchOutcome,
        slot: Option<usize>,
    ) -> CoreResult<()> {
        let mut next = *self;
        let base_filled = params.base_atoms(BaseLots(outcome.base_lots_filled))?;
        match side {
            Side::Bid => {
                next.quote_free = sub_funds(next.quote_free, outcome.taker_cost)?;
                next.base_free = add(next.base_free, base_filled)?;
            }
            Side::Ask => {
                next.base_free = sub_funds(next.base_free, outcome.taker_cost)?;
                let proceeds = outcome
                    .quote_notional
                    .checked_sub(outcome.taker_fee)
                    .ok_or(CoreError::InvariantViolation)?;
                next.quote_free = add(next.quote_free, proceeds)?;
            }
        }
        if let Some(posted) = &outcome.posted {
            let idx = slot.ok_or(CoreError::TooManyOpenOrders)?;
            let entry = next
                .slots
                .get_mut(idx)
                .ok_or(CoreError::TooManyOpenOrders)?;
            if entry.used() {
                return Err(CoreError::TooManyOpenOrders);
            }
            *entry = OrderSlot {
                order_id: posted.order_id.into(),
                client_order_id: posted.client_order_id,
                side: side as u8,
                is_used: 1,
                _pad: [0; 6],
            };
            match side {
                Side::Bid => next.quote_locked = add(next.quote_locked, posted.lock)?,
                Side::Ask => next.base_locked = add(next.base_locked, posted.lock)?,
            }
        }
        *self = next;
        Ok(())
    }

    /// Applies the maker side of a fill; returns the maker fee charged.
    pub fn apply_maker_fill(&mut self, params: &MarketParams, fill: &FillEvent) -> CoreResult<u64> {
        let mut next = *self;
        let maker_side = fill.taker_side()?.opposite();
        let price = PriceTicks::new(fill.price)?;
        let qty = BaseLots(fill.quantity);
        let before = BaseLots(fill.maker_qty_before);
        let after = BaseLots(
            before
                .get()
                .checked_sub(qty.get())
                .ok_or(CoreError::InvariantViolation)?,
        );
        let notional = params.quote_notional(price, qty)?;
        let fee = params.maker_fee_delta(price, before, after)?;
        match maker_side {
            Side::Ask => {
                next.base_locked = sub_locked(next.base_locked, params.base_atoms(qty)?)?;
                let proceeds = notional
                    .checked_sub(fee)
                    .ok_or(CoreError::InvariantViolation)?;
                next.quote_free = add(next.quote_free, proceeds)?;
            }
            Side::Bid => {
                let release = params
                    .bid_lock(price, before)?
                    .checked_sub(params.bid_lock(price, after)?)
                    .ok_or(CoreError::InvariantViolation)?;
                // release == notional + fee by construction of bid_lock.
                next.quote_locked = sub_locked(next.quote_locked, release)?;
                next.base_free = add(next.base_free, params.base_atoms(qty)?)?;
            }
        }
        if fill.maker_out != 0 {
            next.free_slot_of(OrderId::from(fill.maker_order_id))?;
        }
        *self = next;
        Ok(fee)
    }

    /// Applies an out event: unlocks the remainder and frees the slot.
    pub fn apply_out(&mut self, params: &MarketParams, out: &OutEvent) -> CoreResult<()> {
        let mut next = *self;
        let side = out.side()?;
        let order_id = OrderId::from(out.order_id);
        let lock = params.order_lock(side, order_id.price()?, BaseLots(out.quantity))?;
        next.release_lock(side, lock)?;
        next.free_slot_of(order_id)?;
        *self = next;
        Ok(())
    }

    /// Releases an order the owner cancelled directly from the book.
    pub fn apply_cancel(
        &mut self,
        params: &MarketParams,
        side: Side,
        order_id: OrderId,
        remaining: BaseLots,
    ) -> CoreResult<()> {
        let mut next = *self;
        let lock = params.order_lock(side, order_id.price()?, remaining)?;
        next.release_lock(side, lock)?;
        next.free_slot_of(order_id)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deposit_withdraw_checked() {
        let mut oo = OpenOrdersState::zeroed();
        oo.deposit(10, 20).unwrap();
        assert_eq!(oo.withdraw(11, 0), Err(CoreError::InsufficientFunds));
        assert_eq!(oo.base_free, 10, "failed withdraw leaves state unchanged");
        oo.withdraw(10, 5).unwrap();
        assert_eq!((oo.base_free, oo.quote_free), (0, 15));
        assert_eq!(oo.deposit(0, u64::MAX), Err(CoreError::Overflow));
        assert_eq!(oo.quote_free, 15);
    }

    #[test]
    fn slots() {
        let oo = OpenOrdersState::zeroed();
        assert_eq!(oo.find_free_slot(), Some(0));
        assert_eq!(oo.open_order_count(), 0);
        assert_eq!(oo.slot_by_client_id(0), None);
    }
}
