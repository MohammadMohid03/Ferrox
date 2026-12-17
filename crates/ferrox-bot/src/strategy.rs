//! Quote computation: pure functions, no I/O.
//!
//! 1. **Skew.** Inventory away from target shifts a *reservation price*
//!    off the reference mid: long → lower, short → higher, linearly up to
//!    `max_skew_bps` at the position limit. The side that reduces the
//!    inventory becomes the more attractive one.
//! 2. **Ladder.** Level `i` quotes `half_spread + i × spacing` bps either
//!    side of the reservation price. Bids round down and asks round up to
//!    whole ticks, so rounding never tightens the spread.
//! 3. **Post-only safety.** Quotes are clamped one tick behind the
//!    best *external* price (our own orders are cancelled in the same
//!    transaction), so a post-only order cannot be rejected for crossing
//!    the book.
//!
//! Sizes are capped afterwards by [`crate::risk`].

use ferrox_core::units::{BaseLots, PriceTicks, Side};

use crate::units::MicroTicks;

/// Quoting parameters (from [`crate::config::StrategyConfig`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuoteParams {
    /// Distance of the first level from the reservation price.
    pub half_spread_bps: u32,
    /// Levels per side.
    pub levels: u8,
    /// Extra distance per level.
    pub level_spacing_bps: u32,
    /// Size per level.
    pub size_lots: u64,
    /// Inventory target.
    pub target_inventory_lots: i64,
    /// Skew at full position.
    pub max_skew_bps: u32,
    /// Position at which skew is maximal (the risk limit).
    pub max_position_lots: u64,
}

/// One quote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    /// Side.
    pub side: Side,
    /// Limit price.
    pub price: PriceTicks,
    /// Size.
    pub lots: BaseLots,
}

/// Best prices resting on the book that are not ours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExternalTop {
    /// Best external bid (ticks).
    pub bid: Option<u64>,
    /// Best external ask (ticks).
    pub ask: Option<u64>,
}

/// Skew in bps for an inventory deviation (positive = long).
pub fn skew_bps(deviation_lots: i64, p: &QuoteParams) -> i64 {
    let max_pos = i128::from(p.max_position_lots.max(1));
    let raw = i128::from(deviation_lots) * i128::from(p.max_skew_bps) / max_pos;
    let cap = i128::from(p.max_skew_bps);
    i64::try_from(raw.clamp(-cap, cap)).unwrap_or(0)
}

/// Reservation price: the mid shifted against the inventory.
pub fn reservation(mid: MicroTicks, inventory_lots: i64, p: &QuoteParams) -> Option<MicroTicks> {
    let deviation = inventory_lots.saturating_sub(p.target_inventory_lots);
    mid.shift_bps(-skew_bps(deviation, p))
}

/// Computes the desired quotes, best level first on each side.
pub fn quotes(
    mid: MicroTicks,
    inventory_lots: i64,
    p: &QuoteParams,
    top: ExternalTop,
) -> Vec<Quote> {
    let Some(res) = reservation(mid, inventory_lots, p) else {
        return Vec::new();
    };
    let mut bids: Vec<Quote> = Vec::new();
    let mut asks: Vec<Quote> = Vec::new();
    for level in 0..u32::from(p.levels) {
        let offset =
            i64::from(p.half_spread_bps) + i64::from(level) * i64::from(p.level_spacing_bps);
        let bid = res
            .shift_bps(-offset)
            .and_then(MicroTicks::floor)
            .map(|b| match top.ask {
                Some(a) => b.get().min(a.saturating_sub(1)),
                None => b.get(),
            });
        let ask = res
            .shift_bps(offset)
            .and_then(MicroTicks::ceil)
            .map(|a| match top.bid {
                Some(b) => a.get().max(b.saturating_add(1)),
                None => a.get(),
            });
        push_level(&mut bids, Side::Bid, bid, p.size_lots);
        push_level(&mut asks, Side::Ask, ask, p.size_lots);
    }
    // Clamping can push a bid to or above an ask: keep the book uncrossed.
    let best_ask = asks.first().map(|q| q.price.get());
    if let Some(best_ask) = best_ask {
        bids.retain(|q| q.price.get() < best_ask);
    }
    bids.extend(asks);
    bids
}

fn push_level(out: &mut Vec<Quote>, side: Side, price: Option<u64>, lots: u64) {
    let Some(price) = price.and_then(|t| PriceTicks::new(t).ok()) else {
        return;
    };
    // Levels closer than a tick collapse onto the same price: quote it once.
    if out.iter().any(|q| q.price == price) {
        return;
    }
    out.push(Quote {
        side,
        price,
        lots: BaseLots(lots),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::MICRO;
    use proptest::prelude::*;

    fn params() -> QuoteParams {
        QuoteParams {
            half_spread_bps: 20,
            levels: 2,
            level_spacing_bps: 10,
            size_lots: 100,
            target_inventory_lots: 0,
            max_skew_bps: 30,
            max_position_lots: 1_000,
        }
    }

    fn mid(ticks: u64) -> MicroTicks {
        MicroTicks(u128::from(ticks) * MICRO)
    }

    fn prices(q: &[Quote], side: Side) -> Vec<u64> {
        q.iter()
            .filter(|q| q.side == side)
            .map(|q| q.price.get())
            .collect()
    }

    #[test]
    fn symmetric_ladder_when_flat() {
        let q = quotes(mid(100_000), 0, &params(), ExternalTop::default());
        // 20 bps and 30 bps either side of 100_000.
        assert_eq!(prices(&q, Side::Bid), [99_800, 99_700]);
        assert_eq!(prices(&q, Side::Ask), [100_200, 100_300]);
        assert!(q.iter().all(|q| q.lots == BaseLots(100)));
    }

    #[test]
    fn long_inventory_lowers_quotes() {
        // Half the max position long: skew 15 bps down.
        let q = quotes(mid(100_000), 500, &params(), ExternalTop::default());
        assert_eq!(prices(&q, Side::Bid), [99_650, 99_550]);
        assert_eq!(prices(&q, Side::Ask), [100_050, 100_150]);
        // Beyond the limit the skew saturates at 30 bps.
        assert_eq!(skew_bps(5_000, &params()), 30);
        assert_eq!(skew_bps(-5_000, &params()), -30);
    }

    #[test]
    fn never_crosses_external_book() {
        let top = ExternalTop {
            bid: Some(100_250),
            ask: Some(99_900),
        };
        let q = quotes(mid(100_000), 0, &params(), top);
        assert!(prices(&q, Side::Bid).iter().all(|&b| b <= 99_899));
        assert!(prices(&q, Side::Ask).iter().all(|&a| a >= 100_251));
    }

    #[test]
    fn tiny_prices_collapse_duplicate_levels() {
        // At 10 ticks, 20 and 30 bps both round to the neighbouring tick.
        let q = quotes(mid(10), 0, &params(), ExternalTop::default());
        assert_eq!(prices(&q, Side::Bid), [9]);
        assert_eq!(prices(&q, Side::Ask), [11]);
    }

    proptest! {
        #[test]
        fn quotes_are_sane(
            m in 1_000u64..10_000_000,
            inv in -2_000i64..2_000,
            half in 1u32..500,
            spacing in 0u32..100,
            levels in 1u8..=8,
            skew in 0u32..400,
            ext_bid in proptest::option::of(1u64..20_000_000),
            ext_ask in proptest::option::of(1u64..20_000_000),
        ) {
            let p = QuoteParams { half_spread_bps: half, levels, level_spacing_bps: spacing, max_skew_bps: skew, ..params() };
            let top = ExternalTop { bid: ext_bid, ask: ext_ask };
            let q = quotes(mid(m), inv, &p, top);
            let (bids, asks) = (prices(&q, Side::Bid), prices(&q, Side::Ask));
            // Uncrossed, strictly ordered best-first, no duplicates.
            if let (Some(b), Some(a)) = (bids.first(), asks.first()) { prop_assert!(b < a); }
            prop_assert!(bids.windows(2).all(|w| w[0] > w[1]));
            prop_assert!(asks.windows(2).all(|w| w[0] < w[1]));
            prop_assert!(bids.len() <= usize::from(levels) && asks.len() <= usize::from(levels));
            // Post-only safe.
            if let Some(a) = ext_ask { prop_assert!(bids.iter().all(|&b| b < a)); }
            if let Some(b) = ext_bid { prop_assert!(asks.iter().all(|&a| a > b)); }
            // Bids at or below the reservation price, asks at or above.
            let r = reservation(mid(m), inv, &p).unwrap();
            prop_assert!(bids.iter().all(|&b| MicroTicks(u128::from(b) * MICRO) <= r));
            if ext_bid.is_none() { prop_assert!(asks.iter().all(|&a| MicroTicks(u128::from(a) * MICRO) >= r)); }
        }

        #[test]
        fn more_inventory_never_raises_the_bid(m in 1_000u64..10_000_000, inv in -1_500i64..1_500, extra in 1i64..500) {
            let p = params();
            let flat = quotes(mid(m), inv, &p, ExternalTop::default());
            let longer = quotes(mid(m), inv + extra, &p, ExternalTop::default());
            prop_assert!(prices(&longer, Side::Bid)[0] <= prices(&flat, Side::Bid)[0]);
            prop_assert!(prices(&longer, Side::Ask)[0] <= prices(&flat, Side::Ask)[0]);
        }
    }
}
