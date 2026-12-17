//! Risk controls: order size caps, a drawdown stop and a kill switch.
//!
//! - **Max order notional.** Each quote is shrunk so `price × size` stays
//!   under the cap.
//! - **Max position.** Resting orders are counted as if they all filled:
//!   bids may add at most `max − deviation` lots, asks may remove at most
//!   `max + deviation`. The position can never exceed the limit through
//!   our own quotes, even if every one of them fills.
//! - **Drawdown stop.** PnL is marked to the reference price; a fall of
//!   more than `max_drawdown` from the running peak halts trading.
//! - **Kill switch.** Ctrl-C or creating the configured file.
//!
//! A halt is sticky: the bot cancels its orders and stops quoting until a
//! human restarts it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ferrox_core::params::MarketParams;
use ferrox_core::units::{BaseLots, Side};

use crate::strategy::Quote;
use crate::units::MarketUnits;

/// Limits in market units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RiskLimits {
    /// Maximum |inventory − target| in lots.
    pub max_position_lots: u64,
    /// Maximum notional per order (quote atoms).
    pub max_order_notional: u128,
    /// Maximum fall from peak PnL (quote atoms).
    pub max_drawdown: u128,
}

/// Caps quote sizes. `deviation_lots` is inventory minus target.
/// Quotes are processed best-first, so inner levels keep their size and
/// outer levels shrink first. Zero-size quotes are dropped.
pub fn apply_limits(
    quotes: Vec<Quote>,
    deviation_lots: i64,
    limits: &RiskLimits,
    units: &MarketUnits,
) -> Vec<Quote> {
    let max = i128::from(limits.max_position_lots);
    let dev = i128::from(deviation_lots);
    let mut bid_room = u64::try_from((max - dev).max(0)).unwrap_or(u64::MAX);
    let mut ask_room = u64::try_from((max + dev).max(0)).unwrap_or(u64::MAX);
    quotes
        .into_iter()
        .filter_map(|q| {
            let per_lot = units.notional(q.price, BaseLots(1)).max(1);
            let by_notional =
                u64::try_from(limits.max_order_notional / per_lot).unwrap_or(u64::MAX);
            let room = match q.side {
                Side::Bid => &mut bid_room,
                Side::Ask => &mut ask_room,
            };
            let lots = q.lots.get().min(by_notional).min(*room);
            *room -= lots;
            (lots > 0).then_some(Quote {
                lots: BaseLots(lots),
                ..q
            })
        })
        .collect()
}

/// Shrinks quotes to what the holdings can back, best level first: asks
/// need base atoms, bids need quote for notional plus maker fee (the
/// program's exact `bid_lock`). Our old orders are cancelled in the same
/// transaction, so all holdings count as available.
pub fn cap_by_balance(
    quotes: Vec<Quote>,
    base_atoms: i128,
    quote_atoms: i128,
    params: &MarketParams,
) -> Vec<Quote> {
    let mut base_left = u64::try_from(base_atoms.max(0)).unwrap_or(u64::MAX);
    let mut quote_left = u64::try_from(quote_atoms.max(0)).unwrap_or(u64::MAX);
    quotes
        .into_iter()
        .filter_map(|q| {
            let lots = match q.side {
                Side::Ask => {
                    let lots = q.lots.get().min(base_left / params.base_lot_size.max(1));
                    base_left -= lots * params.base_lot_size;
                    lots
                }
                Side::Bid => {
                    let fits = |l: u64| {
                        params
                            .bid_lock(q.price, BaseLots(l))
                            .is_ok_and(|need| need <= quote_left)
                    };
                    // Upper bound from the notional alone, then step down
                    // past the fee rounding.
                    let per_lot = u128::from(q.price.get()) * u128::from(params.quote_tick_size);
                    let bound =
                        u64::try_from(u128::from(quote_left) / per_lot.max(1)).unwrap_or(u64::MAX);
                    let mut lots = q.lots.get().min(bound);
                    while lots > 0 && !fits(lots) {
                        lots -= 1;
                    }
                    quote_left -= params.bid_lock(q.price, BaseLots(lots)).unwrap_or(0);
                    lots
                }
            };
            (lots > 0).then_some(Quote {
                lots: BaseLots(lots),
                ..q
            })
        })
        .collect()
}

/// Why trading stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HaltReason {
    /// PnL fell too far from its peak.
    Drawdown {
        /// Peak PnL (quote atoms).
        peak: i128,
        /// Current PnL.
        pnl: i128,
    },
    /// The kill switch was triggered.
    KillSwitch(&'static str),
}

impl HaltReason {
    /// Metric label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Drawdown { .. } => "drawdown",
            Self::KillSwitch(_) => "kill_switch",
        }
    }
}

/// Tracks the PnL peak and the halt state.
#[derive(Debug)]
pub struct RiskState {
    limits: RiskLimits,
    peak: Option<i128>,
    halted: Option<HaltReason>,
}

impl RiskState {
    /// Fresh state.
    pub fn new(limits: RiskLimits) -> Self {
        Self {
            limits,
            peak: None,
            halted: None,
        }
    }

    /// The limits.
    pub fn limits(&self) -> &RiskLimits {
        &self.limits
    }

    /// Records a PnL mark; returns the halt reason if trading must stop.
    pub fn observe_pnl(&mut self, pnl: i128) -> Option<&HaltReason> {
        let peak = *self.peak.get_or_insert(pnl);
        let peak = peak.max(pnl);
        self.peak = Some(peak);
        let drawdown = u128::try_from(peak - pnl).unwrap_or(0);
        if self.halted.is_none() && drawdown > self.limits.max_drawdown {
            self.halted = Some(HaltReason::Drawdown { peak, pnl });
        }
        self.halted.as_ref()
    }

    /// Current drawdown from peak (quote atoms).
    pub fn drawdown(&self, pnl: i128) -> i128 {
        self.peak.map_or(0, |p| (p - pnl).max(0))
    }

    /// Halts for `reason` (first reason wins).
    pub fn halt(&mut self, reason: HaltReason) {
        self.halted.get_or_insert(reason);
    }

    /// The halt reason, if halted.
    pub fn halted(&self) -> Option<&HaltReason> {
        self.halted.as_ref()
    }
}

/// Kill switch: a shared flag (set by Ctrl-C) plus an optional file.
#[derive(Clone, Debug, Default)]
pub struct KillSwitch {
    flag: Arc<AtomicBool>,
    file: Option<PathBuf>,
}

impl KillSwitch {
    /// A switch that also trips when `file` exists.
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            flag: Arc::default(),
            file,
        }
    }

    /// Trips the switch.
    pub fn trip(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// Whether it has tripped, and how.
    pub fn check(&self) -> Option<&'static str> {
        if self.flag.load(Ordering::SeqCst) {
            Some("signal")
        } else if self.file.as_ref().is_some_and(|f| f.exists()) {
            Some("file")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrox_core::units::PriceTicks;
    use proptest::prelude::*;

    const U: MarketUnits = MarketUnits {
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
        base_decimals: 9,
        quote_decimals: 6,
    };

    fn q(side: Side, price: u64, lots: u64) -> Quote {
        Quote {
            side,
            price: PriceTicks::new(price).unwrap(),
            lots: BaseLots(lots),
        }
    }

    fn limits(max_pos: u64, notional: u128) -> RiskLimits {
        RiskLimits {
            max_position_lots: max_pos,
            max_order_notional: notional,
            max_drawdown: 1_000,
        }
    }

    #[test]
    fn position_limit_counts_resting_orders() {
        let quotes = vec![
            q(Side::Bid, 100, 60),
            q(Side::Bid, 99, 60),
            q(Side::Ask, 101, 60),
            q(Side::Ask, 102, 60),
        ];
        // Long 50 of max 100: bids may add 50, asks may remove 150.
        let out = apply_limits(quotes, 50, &limits(100, u128::MAX), &U);
        assert_eq!(
            out,
            [
                q(Side::Bid, 100, 50),
                q(Side::Ask, 101, 60),
                q(Side::Ask, 102, 60)
            ]
        );
        // At the limit: no bids at all.
        let out = apply_limits(
            vec![q(Side::Bid, 100, 10)],
            100,
            &limits(100, u128::MAX),
            &U,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn notional_cap_shrinks_orders() {
        // 100 ticks × 1 atom per lot-tick = 100 atoms per lot; cap 2_550 → 25 lots.
        let out = apply_limits(vec![q(Side::Ask, 100, 60)], 0, &limits(1_000, 2_550), &U);
        assert_eq!(out, [q(Side::Ask, 100, 25)]);
    }

    #[test]
    fn balance_caps_include_the_maker_fee() {
        let p = MarketParams {
            base_lot_size: 1_000_000,
            quote_tick_size: 1,
            taker_fee_bps: 20,
            maker_fee_bps: 10,
        };
        // 100 lots at 1_000 ticks = 100_000 atoms + 100 fee. Holding 100_099
        // affords only 99 lots (99_000 + 99 fee).
        let out = cap_by_balance(vec![q(Side::Bid, 1_000, 100)], 0, 100_099, &p);
        assert_eq!(out, [q(Side::Bid, 1_000, 99)]);
        let out = cap_by_balance(vec![q(Side::Bid, 1_000, 100)], 0, 100_100, &p);
        assert_eq!(out, [q(Side::Bid, 1_000, 100)]);
        // Asks: 2.5 lots of base → 2 lots, then nothing left.
        let out = cap_by_balance(
            vec![q(Side::Ask, 1_010, 5), q(Side::Ask, 1_020, 5)],
            2_500_000,
            0,
            &p,
        );
        assert_eq!(out, [q(Side::Ask, 1_010, 2)]);
    }

    #[test]
    fn drawdown_halts_and_stays_halted() {
        let mut r = RiskState::new(limits(1, 1));
        assert!(r.observe_pnl(0).is_none());
        assert!(r.observe_pnl(5_000).is_none());
        assert!(r.observe_pnl(4_000).is_none()); // down exactly 1_000: allowed
        assert_eq!(
            r.observe_pnl(3_999),
            Some(&HaltReason::Drawdown {
                peak: 5_000,
                pnl: 3_999
            })
        );
        assert!(r.observe_pnl(10_000).is_some(), "halts are sticky");
        assert_eq!(r.drawdown(4_500), 5_500);
    }

    #[test]
    fn kill_switch_by_flag_and_file() {
        let dir = std::env::temp_dir().join(format!("ferrox-kill-{}", std::process::id()));
        let k = KillSwitch::new(Some(dir.clone()));
        assert_eq!(k.check(), None);
        std::fs::write(&dir, b"").unwrap();
        assert_eq!(k.check(), Some("file"));
        std::fs::remove_file(&dir).unwrap();
        k.clone().trip();
        assert_eq!(k.check(), Some("signal"));
    }

    proptest! {
        #[test]
        fn balance_cap_never_overcommits(
            base in 0i128..10_000_000_000,
            quote in 0i128..10_000_000_000,
            fee in 0u16..100,
            raw in proptest::collection::vec((any::<bool>(), 1u64..100_000, 1u64..5_000), 0..12),
        ) {
            let p = MarketParams { base_lot_size: 1_000_000, quote_tick_size: 1, taker_fee_bps: fee, maker_fee_bps: fee };
            let quotes: Vec<Quote> = raw.iter().map(|&(bid, pr, l)| q(if bid { Side::Bid } else { Side::Ask }, pr, l)).collect();
            let out = cap_by_balance(quotes, base, quote, &p);
            let base_used: u128 = out.iter().filter(|q| q.side == Side::Ask).map(|q| u128::from(q.lots.get()) * 1_000_000).sum();
            let quote_used: u128 = out.iter().filter(|q| q.side == Side::Bid).map(|q| u128::from(p.bid_lock(q.price, q.lots).unwrap())).sum();
            prop_assert!(base_used <= u128::try_from(base).unwrap());
            prop_assert!(quote_used <= u128::try_from(quote).unwrap());
        }

        #[test]
        fn limits_always_hold(
            dev in -3_000i64..3_000,
            max_pos in 1u64..2_000,
            cap in 1u128..10_000_000,
            raw in proptest::collection::vec((any::<bool>(), 1u64..1_000_000, 0u64..5_000), 0..16),
        ) {
            let quotes: Vec<Quote> = raw.iter().map(|&(bid, p, l)| q(if bid { Side::Bid } else { Side::Ask }, p, l.max(1))).collect();
            let l = limits(max_pos, cap);
            let out = apply_limits(quotes.clone(), dev, &l, &U);
            let sum = |s: Side| out.iter().filter(|q| q.side == s).map(|q| i128::from(q.lots.get())).sum::<i128>();
            // Even if every quote fills, |deviation| stays within the limit
            // (or does not grow, when it already exceeded it).
            let max = i128::from(max_pos);
            let dev = i128::from(dev);
            prop_assert!(dev + sum(Side::Bid) <= max.max(dev));
            prop_assert!(dev - sum(Side::Ask) >= (-max).min(dev));
            for o in &out {
                prop_assert!(o.lots.get() > 0);
                prop_assert!(U.notional(o.price, o.lots) <= cap);
                prop_assert!(quotes.iter().any(|i| i.side == o.side && i.price == o.price && i.lots.get() >= o.lots.get()));
            }
        }
    }
}
