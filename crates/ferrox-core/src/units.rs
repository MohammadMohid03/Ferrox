//! Domain newtypes for prices, quantities, order ids and sides.
//!
//! Prices and quantities are integers in *market units*:
//! - one [`BaseLots`] unit is `base_lot_size` base-token atoms;
//! - one [`PriceTicks`] unit means "one base lot costs `quote_tick_size`
//!   quote-token atoms".
//!
//! Using distinct types prevents mixing lots, ticks and raw token atoms.

use bytemuck::{Pod, Zeroable};

use crate::error::{CoreError, CoreResult};

/// Order side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Side {
    /// Buy base with quote.
    Bid = 0,
    /// Sell base for quote.
    Ask = 1,
}

impl Side {
    /// The side an order of this side matches against.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Side::Bid => Side::Ask,
            Side::Ask => Side::Bid,
        }
    }

    /// Decodes a raw discriminant.
    pub const fn try_from_u8(v: u8) -> CoreResult<Self> {
        match v {
            0 => Ok(Side::Bid),
            1 => Ok(Side::Ask),
            _ => Err(CoreError::InvalidEnumValue),
        }
    }
}

/// A price in ticks; always non-zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PriceTicks(u64);

impl PriceTicks {
    /// Creates a price, rejecting zero.
    pub const fn new(ticks: u64) -> CoreResult<Self> {
        if ticks == 0 {
            Err(CoreError::InvalidPrice)
        } else {
            Ok(Self(ticks))
        }
    }

    /// The raw tick count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A quantity of base lots. May be zero (e.g. "nothing filled").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct BaseLots(pub u64);

impl BaseLots {
    /// Zero lots.
    pub const ZERO: Self = Self(0);

    /// The raw lot count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A 128-bit order id stored as two little-endian `u64` words.
///
/// `u128` has 16-byte alignment on `x86_64` but 8-byte alignment on SBF, so a
/// raw `u128` inside a zero-copy account would give the host and the program
/// different layouts. Storing two `u64`s keeps the layout identical
/// everywhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PodU128([u64; 2]);

impl PodU128 {
    /// Reads the value.
    #[must_use]
    pub const fn get(self) -> u128 {
        (self.0[0] as u128) | ((self.0[1] as u128) << 64)
    }
}

impl From<u128> for PodU128 {
    fn from(v: u128) -> Self {
        // Truncation is intended: we split the value into its two halves.
        #[allow(clippy::cast_possible_truncation)]
        Self([v as u64, (v >> 64) as u64])
    }
}

/// Identifies a resting order and encodes its price-time priority.
///
/// Layout: `price << 64 | seq` for asks and `price << 64 | !seq` for bids,
/// where `seq` is a per-market monotonically increasing counter.
///
/// - Asks: the best order is the *minimum* id (lowest price, then oldest).
/// - Bids: the best order is the *maximum* id (highest price, then oldest,
///   because an older `seq` gives a larger `!seq`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct OrderId(pub u128);

impl OrderId {
    /// Builds the id for an order of `side` at `price` with sequence `seq`.
    #[must_use]
    pub const fn new(side: Side, price: PriceTicks, seq: u64) -> Self {
        let low = match side {
            Side::Bid => !seq,
            Side::Ask => seq,
        };
        Self(((price.get() as u128) << 64) | low as u128)
    }

    /// The price encoded in the id.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub const fn price_ticks(self) -> u64 {
        (self.0 >> 64) as u64
    }

    /// The price encoded in the id, as a validated [`PriceTicks`].
    pub const fn price(self) -> CoreResult<PriceTicks> {
        PriceTicks::new(self.price_ticks())
    }

    /// Recovers the sequence number, given the side the id belongs to.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub const fn seq(self, side: Side) -> u64 {
        let low = self.0 as u64;
        match side {
            Side::Bid => !low,
            Side::Ask => low,
        }
    }
}

impl From<OrderId> for PodU128 {
    fn from(id: OrderId) -> Self {
        PodU128::from(id.0)
    }
}

impl From<PodU128> for OrderId {
    fn from(v: PodU128) -> Self {
        OrderId(v.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_price_rejected() {
        assert_eq!(PriceTicks::new(0), Err(CoreError::InvalidPrice));
    }

    #[test]
    fn bid_priority_prefers_higher_price_then_older() {
        let p10 = PriceTicks::new(10).unwrap();
        let p11 = PriceTicks::new(11).unwrap();
        let old = OrderId::new(Side::Bid, p10, 1);
        let new = OrderId::new(Side::Bid, p10, 2);
        let better = OrderId::new(Side::Bid, p11, 3);
        assert!(old > new, "older bid at same price ranks higher");
        assert!(better > old, "higher bid price ranks higher");
        assert_eq!(old.seq(Side::Bid), 1);
        assert_eq!(old.price_ticks(), 10);
    }

    #[test]
    fn ask_priority_prefers_lower_price_then_older() {
        let p10 = PriceTicks::new(10).unwrap();
        let p9 = PriceTicks::new(9).unwrap();
        let old = OrderId::new(Side::Ask, p10, 1);
        let new = OrderId::new(Side::Ask, p10, 2);
        let better = OrderId::new(Side::Ask, p9, 3);
        assert!(old < new);
        assert!(better < old);
        assert_eq!(new.seq(Side::Ask), 2);
    }

    #[test]
    fn pod_u128_roundtrip() {
        let v = 0xDEAD_BEEF_0000_0001_FFFF_0000_1234_5678u128;
        assert_eq!(PodU128::from(v).get(), v);
    }
}
