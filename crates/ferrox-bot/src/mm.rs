//! Market-maker loop, independent of where orders go.
//!
//! Each tick:
//! 1. Kill switch, then halt state: a halted bot cancels once and idles.
//! 2. Reference price. If unavailable, quotes are pulled: never quote on
//!    stale data.
//! 3. Venue snapshot: holdings, our resting orders, best external prices.
//! 4. PnL, marked to the reference price, feeds the drawdown stop.
//! 5. Re-quote if any trigger fires: interval elapsed, reference moved past
//!    the threshold, a fill changed our holdings, our resting set changed,
//!    or we have no quotes out. Quotes come from [`strategy`] and are capped
//!    by [`risk`]; the venue replaces old quotes with new ones atomically.
//!
//! Inventory is measured from the holdings at start, so `target = 0` means
//! "stay where you started".

use std::future::Future;
use std::time::{Duration, Instant};

use ferrox_core::params::MarketParams;
use ferrox_core::units::Side;
use tracing::{info, info_span, warn, Instrument};

use crate::price::{PriceError, RefPrice, ReferencePrice};
use crate::risk::{apply_limits, cap_by_balance, HaltReason, KillSwitch, RiskState};
use crate::strategy::{quotes, ExternalTop, Quote, QuoteParams};
use crate::telemetry;
use crate::units::{format_decimal, MarketUnits, MicroTicks};

/// Venue state at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Base atoms held (free + locked in orders).
    pub base_atoms: i128,
    /// Quote atoms held (free + locked).
    pub quote_atoms: i128,
    /// Order ids of our resting orders (sorted).
    pub resting: Vec<u128>,
    /// Best prices of other participants.
    pub top: ExternalTop,
}

/// Where quotes go: the chain, or a simulation.
pub trait Venue: Send {
    /// Error type.
    type Error: std::fmt::Display + Send;
    /// Current state.
    fn snapshot(&mut self) -> impl Future<Output = Result<Snapshot, Self::Error>> + Send;
    /// Atomically replaces all our resting orders with `quotes`.
    fn replace(&mut self, quotes: &[Quote])
        -> impl Future<Output = Result<(), Self::Error>> + Send;
    /// Cancels all our resting orders.
    fn cancel_all(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Loop settings.
#[derive(Clone, Copy, Debug)]
pub struct MmSettings {
    /// Strategy parameters.
    pub params: QuoteParams,
    /// Re-quote at least this often.
    pub requote_interval: Duration,
    /// Re-quote when the reference moves this far.
    pub requote_threshold_bps: u32,
    /// Loop tick.
    pub tick: Duration,
    /// Market lot, tick and fee parameters (for balance locks).
    pub market: MarketParams,
}

/// What one tick did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TickOutcome {
    /// New quotes were placed.
    Requoted(Vec<Quote>),
    /// Nothing needed changing.
    Held,
    /// No price: quotes pulled.
    NoPrice,
    /// Trading is halted.
    Halted(HaltReason),
}

/// The market maker.
pub struct MarketMaker<V, P> {
    venue: V,
    price: P,
    units: MarketUnits,
    settings: MmSettings,
    risk: RiskState,
    kill: KillSwitch,
    start: Option<(i128, i128)>,
    last: Option<LastQuote>,
    quotes_out: bool,
    quoted_lots: u128,
    filled_lots: u128,
}

struct LastQuote {
    at: Instant,
    mid: MicroTicks,
    base_atoms: i128,
    resting: Vec<u128>,
}

impl<V: Venue, P: ReferencePrice> MarketMaker<V, P> {
    /// Creates a market maker.
    pub fn new(
        venue: V,
        price: P,
        units: MarketUnits,
        settings: MmSettings,
        risk: RiskState,
        kill: KillSwitch,
    ) -> Self {
        Self {
            venue,
            price,
            units,
            settings,
            risk,
            kill,
            start: None,
            last: None,
            quotes_out: false,
            quoted_lots: 0,
            filled_lots: 0,
        }
    }

    /// The venue (for inspection in tests and reports).
    pub fn venue(&self) -> &V {
        &self.venue
    }

    /// The venue, mutably (e.g. to take a snapshot outside the loop).
    pub fn venue_mut(&mut self) -> &mut V {
        &mut self.venue
    }

    /// PnL in quote atoms: holdings change, base valued at `mark`.
    pub fn pnl(&self, snap: &Snapshot, mark: MicroTicks) -> i128 {
        let Some((b0, q0)) = self.start else { return 0 };
        let base_delta_lots = (snap.base_atoms - b0) / i128::from(self.units.base_lot_size.max(1));
        self.units.notional_micro(mark, base_delta_lots) + (snap.quote_atoms - q0)
    }

    fn inventory_lots(&self, snap: &Snapshot) -> i64 {
        let b0 = self.start.map_or(snap.base_atoms, |s| s.0);
        i64::try_from((snap.base_atoms - b0) / i128::from(self.units.base_lot_size.max(1)))
            .unwrap_or(0)
    }

    async fn pull_quotes(&mut self) {
        if self.quotes_out {
            match self.venue.cancel_all().await {
                Ok(()) => self.quotes_out = false,
                Err(e) => warn!(error = %e, "cancel failed"),
            }
        }
    }

    /// Runs one tick.
    pub async fn tick(&mut self) -> TickOutcome {
        if let Some(how) = self.kill.check() {
            self.halt(HaltReason::KillSwitch(how));
        }
        if let Some(reason) = self.risk.halted().cloned() {
            self.pull_quotes().await;
            return TickOutcome::Halted(reason);
        }

        let reference = match self.price.price().await {
            Ok(p) => p,
            Err(e) => return self.no_price(e).await,
        };
        metrics::gauge!(telemetry::REFERENCE).set(self.units.price_f64(reference.mid));

        let snap = match self.venue.snapshot().await {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "snapshot failed");
                return TickOutcome::Held;
            }
        };
        self.start
            .get_or_insert((snap.base_atoms, snap.quote_atoms));
        self.track_fills(&snap);

        let pnl = self.pnl(&snap, reference.mid);
        metrics::gauge!(telemetry::PNL).set(self.quote_f64(pnl));
        metrics::gauge!(telemetry::DRAWDOWN).set(self.quote_f64(self.risk.drawdown(pnl)));
        if let Some(reason) = self.risk.observe_pnl(pnl).cloned() {
            self.halt(reason.clone());
            self.pull_quotes().await;
            return TickOutcome::Halted(reason);
        }

        if !self.should_requote(&snap, &reference) {
            return TickOutcome::Held;
        }
        let inventory = self.inventory_lots(&snap);
        metrics::gauge!(telemetry::INVENTORY).set(inventory as f64);
        let deviation = inventory.saturating_sub(self.settings.params.target_inventory_lots);
        let wanted = quotes(reference.mid, inventory, &self.settings.params, snap.top);
        let capped = apply_limits(wanted, deviation, self.risk.limits(), &self.units);
        let capped = cap_by_balance(
            capped,
            snap.base_atoms,
            snap.quote_atoms,
            &self.settings.market,
        );

        match self.venue.replace(&capped).await {
            Ok(()) => {
                self.quotes_out = !capped.is_empty();
                for q in &capped {
                    let side = side_label(q.side);
                    metrics::counter!(telemetry::QUOTES, "side" => side).increment(1);
                    metrics::counter!(telemetry::QUOTED_LOTS, "side" => side)
                        .increment(q.lots.get());
                    self.quoted_lots += u128::from(q.lots.get());
                }
                // Re-read so the resting set reflects the new orders.
                let resting = match self.venue.snapshot().await {
                    Ok(s) => s.resting,
                    Err(_) => Vec::new(),
                };
                self.last = Some(LastQuote {
                    at: Instant::now(),
                    mid: reference.mid,
                    base_atoms: snap.base_atoms,
                    resting,
                });
                info!(
                    reference = %self.units.price_string(reference.mid),
                    inventory,
                    pnl = %format_decimal(pnl, u32::from(self.units.quote_decimals)),
                    quotes = capped.len(),
                    "requoted"
                );
                TickOutcome::Requoted(capped)
            }
            Err(e) => {
                warn!(error = %e, "replace failed; retrying next tick");
                TickOutcome::Held
            }
        }
    }

    async fn no_price(&mut self, e: PriceError) -> TickOutcome {
        warn!(error = %e, "no usable reference price; pulling quotes");
        self.pull_quotes().await;
        self.last = None;
        TickOutcome::NoPrice
    }

    fn halt(&mut self, reason: HaltReason) {
        if self.risk.halted().is_none() {
            warn!(?reason, "trading halted");
            metrics::counter!(telemetry::HALTS, "reason" => reason.label()).increment(1);
        }
        self.risk.halt(reason);
    }

    fn track_fills(&mut self, snap: &Snapshot) {
        let Some(last) = &self.last else { return };
        let delta =
            (snap.base_atoms - last.base_atoms) / i128::from(self.units.base_lot_size.max(1));
        if delta == 0 {
            return;
        }
        let (side, lots) = if delta > 0 {
            ("bid", delta)
        } else {
            ("ask", -delta)
        };
        let lots = u64::try_from(lots).unwrap_or(u64::MAX);
        metrics::counter!(telemetry::FILLS, "side" => side).increment(1);
        metrics::counter!(telemetry::FILLED_LOTS, "side" => side).increment(lots);
        self.filled_lots += u128::from(lots);
        if self.quoted_lots > 0 {
            metrics::gauge!(telemetry::FILL_RATE)
                .set(self.filled_lots as f64 / self.quoted_lots as f64);
        }
        info!(side, lots, "fill detected");
    }

    fn should_requote(&self, snap: &Snapshot, reference: &RefPrice) -> bool {
        let Some(last) = &self.last else { return true };
        last.at.elapsed() >= self.settings.requote_interval
            || reference.mid.bps_from(last.mid).unsigned_abs()
                >= u64::from(self.settings.requote_threshold_bps)
            || snap.base_atoms != last.base_atoms
            || snap.resting != last.resting
            || (!self.quotes_out && !snap.resting.is_empty())
    }

    fn quote_f64(&self, atoms: i128) -> f64 {
        format_decimal(atoms, u32::from(self.units.quote_decimals))
            .parse()
            .unwrap_or(f64::NAN)
    }

    /// Ticks until `shutdown` resolves, then cancels all quotes.
    pub async fn run(&mut self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        let mut interval = tokio::time::interval(self.settings.tick);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut n: u64 = 0;
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = &mut shutdown => break,
            }
            n += 1;
            self.tick().instrument(info_span!("tick", n)).await;
        }
        info!("shutting down: cancelling quotes");
        self.quotes_out = true;
        self.pull_quotes().await;
    }
}

fn side_label(side: Side) -> &'static str {
    match side {
        Side::Bid => "bid",
        Side::Ask => "ask",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::price::FixedSource;
    use crate::risk::RiskLimits;
    use crate::units::MICRO;
    use std::sync::{Arc, Mutex};

    const U: MarketUnits = MarketUnits {
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
        base_decimals: 9,
        quote_decimals: 6,
    };

    /// Venue whose state the test edits directly.
    #[derive(Clone, Default)]
    struct FakeVenue {
        state: Arc<Mutex<Snapshot>>,
        replaced: Arc<Mutex<Vec<Vec<Quote>>>>,
        cancels: Arc<Mutex<u32>>,
    }

    impl Venue for FakeVenue {
        type Error = String;
        async fn snapshot(&mut self) -> Result<Snapshot, String> {
            Ok(self.state.lock().unwrap().clone())
        }
        async fn replace(&mut self, quotes: &[Quote]) -> Result<(), String> {
            self.replaced.lock().unwrap().push(quotes.to_vec());
            self.state.lock().unwrap().resting = (0..quotes.len() as u128).collect();
            Ok(())
        }
        async fn cancel_all(&mut self) -> Result<(), String> {
            *self.cancels.lock().unwrap() += 1;
            self.state.lock().unwrap().resting.clear();
            Ok(())
        }
    }

    fn settings() -> MmSettings {
        MmSettings {
            params: QuoteParams {
                half_spread_bps: 20,
                levels: 1,
                level_spacing_bps: 10,
                size_lots: 100,
                target_inventory_lots: 0,
                max_skew_bps: 30,
                max_position_lots: 1_000,
            },
            requote_interval: Duration::from_secs(3600),
            requote_threshold_bps: 5,
            tick: Duration::from_millis(1),
            market: MarketParams {
                base_lot_size: 1_000_000,
                quote_tick_size: 1,
                taker_fee_bps: 0,
                maker_fee_bps: 0,
            },
        }
    }

    fn mm(
        venue: FakeVenue,
        drawdown: u128,
        kill: KillSwitch,
    ) -> MarketMaker<FakeVenue, FixedSource> {
        let limits = RiskLimits {
            max_position_lots: 1_000,
            max_order_notional: u128::MAX,
            max_drawdown: drawdown,
        };
        MarketMaker::new(
            venue,
            FixedSource(MicroTicks(100_000 * MICRO)),
            U,
            settings(),
            RiskState::new(limits),
            kill,
        )
    }

    fn start_state() -> Snapshot {
        Snapshot {
            base_atoms: 10_000_000_000,
            quote_atoms: 1_000_000_000,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn quotes_then_holds_then_requotes_on_fill() {
        let v = FakeVenue::default();
        *v.state.lock().unwrap() = start_state();
        let mut m = mm(v.clone(), u128::MAX, KillSwitch::default());
        let TickOutcome::Requoted(q) = m.tick().await else {
            panic!("expected quotes")
        };
        assert_eq!(q.len(), 2);
        assert_eq!(m.tick().await, TickOutcome::Held);

        // Our bid filled 100 lots at 99_800: +0.1 base, −9.98 quote.
        {
            let mut s = v.state.lock().unwrap();
            s.base_atoms += 100_000_000;
            s.quote_atoms -= 9_980_000;
        }
        let TickOutcome::Requoted(q) = m.tick().await else {
            panic!("fill should trigger a requote")
        };
        // Long 100 lots: skew 3 bps down.
        assert_eq!(q[0].price.get(), 99_770);
        // PnL marked at 100_000 ticks: 100 lots × 100_000 − 9_980_000 = +20_000 atoms.
        let snap = v.state.lock().unwrap().clone();
        assert_eq!(m.pnl(&snap, MicroTicks(100_000 * MICRO)), 20_000);
    }

    #[tokio::test]
    async fn drawdown_halts_and_cancels() {
        let v = FakeVenue::default();
        *v.state.lock().unwrap() = start_state();
        let mut m = mm(v.clone(), 5_000, KillSwitch::default());
        assert!(matches!(m.tick().await, TickOutcome::Requoted(_)));
        v.state.lock().unwrap().quote_atoms -= 5_001;
        assert!(matches!(
            m.tick().await,
            TickOutcome::Halted(HaltReason::Drawdown { .. })
        ));
        assert_eq!(*v.cancels.lock().unwrap(), 1);
        // Stays halted, does not cancel again.
        assert!(matches!(m.tick().await, TickOutcome::Halted(_)));
        assert_eq!(*v.cancels.lock().unwrap(), 1);
        assert_eq!(v.replaced.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn kill_switch_cancels_and_run_cleans_up() {
        let v = FakeVenue::default();
        *v.state.lock().unwrap() = start_state();
        let kill = KillSwitch::default();
        let mut m = mm(v.clone(), u128::MAX, kill.clone());
        assert!(matches!(m.tick().await, TickOutcome::Requoted(_)));
        kill.trip();
        assert_eq!(
            m.tick().await,
            TickOutcome::Halted(HaltReason::KillSwitch("signal"))
        );
        assert!(v.state.lock().unwrap().resting.is_empty());

        // run() cancels on shutdown.
        let v2 = FakeVenue::default();
        *v2.state.lock().unwrap() = start_state();
        let mut m2 = mm(v2.clone(), u128::MAX, KillSwitch::default());
        m2.run(tokio::time::sleep(Duration::from_millis(20))).await;
        assert!(!v2.replaced.lock().unwrap().is_empty());
        assert!(*v2.cancels.lock().unwrap() >= 1);
        assert!(v2.state.lock().unwrap().resting.is_empty());
    }

    #[tokio::test]
    async fn position_limit_stops_bids() {
        let v = FakeVenue::default();
        *v.state.lock().unwrap() = start_state();
        let mut m = mm(v.clone(), u128::MAX, KillSwitch::default());
        m.tick().await;
        // Bought 1_000 lots: at the limit, only asks are allowed.
        v.state.lock().unwrap().base_atoms += 1_000_000_000;
        let TickOutcome::Requoted(q) = m.tick().await else {
            panic!()
        };
        assert!(q.iter().all(|q| q.side == Side::Ask));
    }
}
