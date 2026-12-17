//! Market parameters and the fixed-point math built on them.
//!
//! Rounding policy: amounts **charged** to users round up, amounts
//! **credited** round down, so rounding can never leave the vaults short.
//! Locked amounts are always computed from an order's *remaining* quantity,
//! and fills release the difference between two such values. The releases of
//! all fills of an order therefore telescope to exactly its initial lock:
//! repeated partial fills cannot accumulate rounding drift.

use crate::error::{CoreError, CoreResult};
use crate::units::{BaseLots, PriceTicks, Side};

/// Basis-point denominator (1 bp = 0.01 %).
pub const BPS_DENOMINATOR: u64 = 10_000;

/// Highest allowed fee: 10 %.
pub const MAX_FEE_BPS: u16 = 1_000;

/// The numeric configuration of a market.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketParams {
    /// Base-token atoms per base lot.
    pub base_lot_size: u64,
    /// Quote-token atoms per base lot per price tick.
    pub quote_tick_size: u64,
    /// Fee charged to takers on their quote notional.
    pub taker_fee_bps: u16,
    /// Fee charged to makers on their quote notional; never above the taker fee.
    pub maker_fee_bps: u16,
}

impl MarketParams {
    /// Checks the parameters are usable.
    ///
    /// Requires non-zero lot and tick sizes, `taker_fee_bps <= MAX_FEE_BPS`
    /// and `maker_fee_bps <= taker_fee_bps`. Maker rebates are deliberately
    /// unsupported: a negative fee lets fee accounting go below zero.
    pub const fn validate(&self) -> CoreResult<()> {
        if self.base_lot_size == 0
            || self.quote_tick_size == 0
            || self.taker_fee_bps > MAX_FEE_BPS
            || self.maker_fee_bps > self.taker_fee_bps
        {
            return Err(CoreError::InvalidMarketParams);
        }
        Ok(())
    }

    /// Quote atoms exchanged for `qty` lots at `price`: `price * qty * tick`.
    pub fn quote_notional(&self, price: PriceTicks, qty: BaseLots) -> CoreResult<u64> {
        let n = u128::from(price.get())
            .checked_mul(u128::from(qty.get()))
            .and_then(|v| v.checked_mul(u128::from(self.quote_tick_size)))
            .ok_or(CoreError::Overflow)?;
        u64::try_from(n).map_err(|_| CoreError::Overflow)
    }

    /// Base atoms in `qty` lots.
    pub fn base_atoms(&self, qty: BaseLots) -> CoreResult<u64> {
        qty.get()
            .checked_mul(self.base_lot_size)
            .ok_or(CoreError::Overflow)
    }

    /// Taker fee on `notional`, rounded up.
    pub fn taker_fee(&self, notional: u64) -> CoreResult<u64> {
        fee_ceil(notional, self.taker_fee_bps)
    }

    /// Maker fee on `notional`, rounded up.
    pub fn maker_fee(&self, notional: u64) -> CoreResult<u64> {
        fee_ceil(notional, self.maker_fee_bps)
    }

    /// Quote locked by a resting bid of `qty` lots at `price`: its notional
    /// plus the maker fee it may owe.
    pub fn bid_lock(&self, price: PriceTicks, qty: BaseLots) -> CoreResult<u64> {
        let notional = self.quote_notional(price, qty)?;
        notional
            .checked_add(self.maker_fee(notional)?)
            .ok_or(CoreError::Overflow)
    }

    /// Funds locked by a resting order: quote for bids, base for asks.
    pub fn order_lock(&self, side: Side, price: PriceTicks, qty: BaseLots) -> CoreResult<u64> {
        match side {
            Side::Bid => self.bid_lock(price, qty),
            Side::Ask => self.base_atoms(qty),
        }
    }

    /// Maker fee owed when a resting order at `price` shrinks from `before`
    /// to `after` lots: `fee(notional(before)) - fee(notional(after))`.
    ///
    /// Summed over all fills of one order this telescopes to the fee on the
    /// order's full notional, so rounding never compounds.
    pub fn maker_fee_delta(
        &self,
        price: PriceTicks,
        before: BaseLots,
        after: BaseLots,
    ) -> CoreResult<u64> {
        if after > before {
            return Err(CoreError::InvariantViolation);
        }
        let fee_before = self.maker_fee(self.quote_notional(price, before)?)?;
        let fee_after = self.maker_fee(self.quote_notional(price, after)?)?;
        fee_before
            .checked_sub(fee_after)
            .ok_or(CoreError::InvariantViolation)
    }
}

/// `ceil(amount * bps / 10_000)`.
///
/// Uses `u64` arithmetic when `amount * bps` fits (any amount below
/// ~1.8e15 atoms), falling back to `u128` otherwise. The result is identical
/// either way; the fast path exists because 128-bit division is a software
/// routine on SBF and dominated per-fill compute cost.
pub fn fee_ceil(amount: u64, bps: u16) -> CoreResult<u64> {
    if let Some(numerator) = amount.checked_mul(u64::from(bps)) {
        return Ok(numerator.div_ceil(BPS_DENOMINATOR));
    }
    let numerator = u128::from(amount) * u128::from(bps);
    let denom = u128::from(BPS_DENOMINATOR);
    let fee = numerator.div_ceil(denom);
    u64::try_from(fee).map_err(|_| CoreError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> MarketParams {
        MarketParams {
            base_lot_size: 1_000,
            quote_tick_size: 10,
            taker_fee_bps: 30,
            maker_fee_bps: 10,
        }
    }

    #[test]
    fn validate_rules() {
        assert!(params().validate().is_ok());
        let mut p = params();
        p.base_lot_size = 0;
        assert_eq!(p.validate(), Err(CoreError::InvalidMarketParams));
        let mut p = params();
        p.maker_fee_bps = 31;
        assert_eq!(p.validate(), Err(CoreError::InvalidMarketParams));
        let mut p = params();
        p.taker_fee_bps = MAX_FEE_BPS + 1;
        p.maker_fee_bps = 0;
        assert_eq!(p.validate(), Err(CoreError::InvalidMarketParams));
    }

    #[test]
    fn fee_rounds_up() {
        assert_eq!(fee_ceil(0, 30), Ok(0));
        assert_eq!(fee_ceil(1, 30), Ok(1));
        assert_eq!(fee_ceil(10_000, 30), Ok(30));
        assert_eq!(fee_ceil(10_001, 30), Ok(31));
        assert_eq!(fee_ceil(u64::MAX, 10_000), Ok(u64::MAX));
    }

    proptest::proptest! {
        /// The u64 fast path agrees with exact u128 arithmetic everywhere.
        #[test]
        fn fee_fast_path_matches_u128(amount in proptest::prelude::any::<u64>(), bps in 0u16..=10_000) {
            let exact = (u128::from(amount) * u128::from(bps)).div_ceil(10_000);
            proptest::prop_assert_eq!(u128::from(fee_ceil(amount, bps).unwrap()), exact);
        }
    }

    #[test]
    fn notional_overflow_detected() {
        let p = params();
        let price = PriceTicks::new(u64::MAX).unwrap();
        assert_eq!(
            p.quote_notional(price, BaseLots(2)),
            Err(CoreError::Overflow)
        );
        assert_eq!(p.base_atoms(BaseLots(u64::MAX)), Err(CoreError::Overflow));
    }

    #[test]
    fn maker_fee_deltas_telescope() {
        let p = params();
        let price = PriceTicks::new(333).unwrap();
        let total = p
            .maker_fee(p.quote_notional(price, BaseLots(97)).unwrap())
            .unwrap();
        let mut sum = 0;
        let mut remaining = 97u64;
        for chunk in [1u64, 13, 7, 50, 26] {
            sum += p
                .maker_fee_delta(price, BaseLots(remaining), BaseLots(remaining - chunk))
                .unwrap();
            remaining -= chunk;
        }
        assert_eq!(remaining, 0);
        assert_eq!(sum, total);
    }
}
