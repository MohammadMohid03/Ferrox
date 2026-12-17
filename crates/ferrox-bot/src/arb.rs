//! Paper arbitrage: Ferrox book vs Jupiter quotes.
//!
//! **Never sends a transaction.** This module has no access to a signer or
//! executor; it only reads the Ferrox API and Jupiter's quote API.
//!
//! For a fixed size, each poll evaluates both directions:
//!
//! - **Buy Ferrox, sell Jupiter.** Walk the Ferrox asks for the size; the
//!   cost is the notional plus the taker fee (rounded up, as on-chain).
//!   Proceeds are a Jupiter `ExactIn` quote selling that much base.
//! - **Buy Jupiter, sell Ferrox.** A Jupiter `ExactOut` quote for the base;
//!   proceeds are walking the Ferrox bids, minus the taker fee.
//!
//! Profit = proceeds − cost − a fixed transaction cost. Jupiter's
//! `outAmount`/`inAmount` already include AMM fees and price impact. A
//! result at or above `min_profit_bps` becomes a simulated trade that adds
//! to the paper PnL. The paper book does not move when we "trade", so a
//! level is not taken twice: after a simulated trade in one direction, that
//! direction is skipped until the relevant Ferrox side changes.
//!
//! The Ferrox token amounts are mapped 1:1 onto the configured real mints
//! (SOL/USDC by default), rescaling for decimals.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use ferrox_core::params::MarketParams;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::api::{ApiError, Book, FerroxApi, Level};
use crate::telemetry;
use crate::units::{format_decimal, MarketUnits};

/// Trade direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Buy on Ferrox, sell on Jupiter.
    BuyFerroxSellJupiter,
    /// Buy on Jupiter, sell on Ferrox.
    BuyJupiterSellFerrox,
}

impl Direction {
    fn label(self) -> &'static str {
        match self {
            Self::BuyFerroxSellJupiter => "buy_ferrox_sell_jupiter",
            Self::BuyJupiterSellFerrox => "buy_jupiter_sell_ferrox",
        }
    }
}

/// One evaluation, all amounts in Ferrox quote atoms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Evaluation {
    /// Direction.
    pub direction: Direction,
    /// Size in lots.
    pub lots: u64,
    /// What the buy leg costs.
    pub cost: i128,
    /// What the sell leg returns.
    pub proceeds: i128,
    /// Fixed transaction cost.
    pub tx_cost: i128,
    /// Proceeds − cost − tx cost.
    pub profit: i128,
    /// Profit in basis points of the cost.
    pub edge_bps: i64,
}

/// Rescales a token amount between decimal precisions (rounding down).
pub fn rescale(amount: u128, from: u8, to: u8) -> u128 {
    if to >= from {
        amount.saturating_mul(10u128.saturating_pow(u32::from(to - from)))
    } else {
        amount / 10u128.pow(u32::from(from - to))
    }
}

/// Rescales, rounding up (for amounts we pay).
pub fn rescale_ceil(amount: u128, from: u8, to: u8) -> u128 {
    if to >= from {
        rescale(amount, from, to)
    } else {
        amount.div_ceil(10u128.pow(u32::from(from - to)))
    }
}

/// Notional (quote atoms, before fees) of taking `lots` from `levels`;
/// `None` if the book is too thin.
pub fn walk(levels: &[Level], lots: u64, quote_tick_size: u64) -> Option<u128> {
    let mut left = lots;
    let mut notional: u128 = 0;
    for l in levels {
        if left == 0 {
            break;
        }
        let take = l.lots.min(left);
        notional += u128::from(l.ticks) * u128::from(take) * u128::from(quote_tick_size);
        left -= take;
    }
    (left == 0).then_some(notional)
}

fn taker_fee(params: &MarketParams, notional: u128) -> u128 {
    // Same rounding as the program (`fee_ceil`), in u128.
    (notional * u128::from(params.taker_fee_bps)).div_ceil(10_000)
}

fn finish(
    direction: Direction,
    lots: u64,
    cost: i128,
    proceeds: i128,
    tx_cost: i128,
) -> Evaluation {
    let profit = proceeds - cost - tx_cost;
    let edge_bps = if cost > 0 {
        i64::try_from(profit * 10_000 / cost).unwrap_or(i64::MAX)
    } else {
        0
    };
    Evaluation {
        direction,
        lots,
        cost,
        proceeds,
        tx_cost,
        profit,
        edge_bps,
    }
}

/// Buy `lots` on Ferrox, sell on Jupiter for `jupiter_out` quote atoms.
pub fn buy_ferrox(
    book: &Book,
    lots: u64,
    params: &MarketParams,
    jupiter_out: u128,
    tx_cost: u128,
) -> Option<Evaluation> {
    let notional = walk(&book.asks, lots, params.quote_tick_size)?;
    let cost = notional + taker_fee(params, notional);
    Some(finish(
        Direction::BuyFerroxSellJupiter,
        lots,
        cost as i128,
        jupiter_out as i128,
        tx_cost as i128,
    ))
}

/// Buy on Jupiter for `jupiter_in` quote atoms, sell `lots` on Ferrox.
pub fn sell_ferrox(
    book: &Book,
    lots: u64,
    params: &MarketParams,
    jupiter_in: u128,
    tx_cost: u128,
) -> Option<Evaluation> {
    let notional = walk(&book.bids, lots, params.quote_tick_size)?;
    let proceeds = notional.saturating_sub(taker_fee(params, notional));
    Some(finish(
        Direction::BuyJupiterSellFerrox,
        lots,
        jupiter_in as i128,
        proceeds as i128,
        tx_cost as i128,
    ))
}

/// Jupiter quote API client (read-only).
pub struct Jupiter {
    http: reqwest::Client,
    base: String,
    api_key: Option<SecretString>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawQuote {
    in_amount: String,
    out_amount: String,
}

/// A Jupiter quote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JupQuote {
    /// Input atoms.
    pub in_amount: u128,
    /// Output atoms.
    pub out_amount: u128,
}

/// Jupiter failures.
#[derive(Debug, thiserror::Error)]
pub enum JupiterError {
    /// HTTP error (the URL is not included).
    #[error("jupiter: {0}")]
    Http(String),
    /// Unparseable amount.
    #[error("jupiter: bad amount {0:?}")]
    BadAmount(String),
}

impl Jupiter {
    /// Client for the swap API at `base` (e.g. `https://lite-api.jup.ag/swap/v1`).
    pub fn new(http: reqwest::Client, base: &str, api_key: Option<SecretString>) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            api_key,
        }
    }

    /// Quotes a swap. `exact_out` makes `amount` the output amount.
    pub async fn quote(
        &self,
        input: &str,
        output: &str,
        amount: u128,
        exact_out: bool,
        slippage_bps: u32,
    ) -> Result<JupQuote, JupiterError> {
        let mode = if exact_out { "ExactOut" } else { "ExactIn" };
        let url = format!(
            "{}/quote?inputMint={input}&outputMint={output}&amount={amount}&slippageBps={slippage_bps}&swapMode={mode}",
            self.base
        );
        let mut req = self.http.get(url);
        if let Some(key) = &self.api_key {
            req = req.header("x-api-key", key.expose_secret());
        }
        let http = |e: reqwest::Error| JupiterError::Http(e.without_url().to_string());
        let raw: RawQuote = req
            .send()
            .await
            .map_err(http)?
            .error_for_status()
            .map_err(http)?
            .json()
            .await
            .map_err(http)?;
        let n = |s: &str| {
            s.parse::<u128>()
                .map_err(|_| JupiterError::BadAmount(s.to_string()))
        };
        Ok(JupQuote {
            in_amount: n(&raw.in_amount)?,
            out_amount: n(&raw.out_amount)?,
        })
    }
}

/// Settings resolved to atoms.
#[derive(Clone, Debug)]
pub struct ArbSettings {
    /// Real base mint.
    pub base_mint: String,
    /// Its decimals.
    pub base_mint_decimals: u8,
    /// Real quote mint.
    pub quote_mint: String,
    /// Its decimals.
    pub quote_mint_decimals: u8,
    /// Size in lots.
    pub size_lots: u64,
    /// Threshold for a simulated trade.
    pub min_profit_bps: u32,
    /// Fixed cost per round trip (Ferrox quote atoms).
    pub tx_cost: u128,
    /// Jupiter slippage.
    pub slippage_bps: u32,
    /// Poll interval.
    pub interval: Duration,
    /// JSON-lines log.
    pub log_file: Option<PathBuf>,
}

/// Paper arbitrage state.
pub struct PaperArb {
    ferrox: FerroxApi,
    jupiter: Jupiter,
    units: MarketUnits,
    params: MarketParams,
    s: ArbSettings,
    /// Simulated PnL (quote atoms).
    pub pnl: i128,
    /// Simulated trades.
    pub trades: u64,
    last_taken: [Option<Vec<Level>>; 2],
}

#[derive(Serialize)]
struct LogLine<'a> {
    ts: String,
    direction: Direction,
    lots: u64,
    cost: &'a str,
    proceeds: &'a str,
    tx_cost: &'a str,
    profit: &'a str,
    edge_bps: i64,
    taken: bool,
    total_pnl: &'a str,
}

impl PaperArb {
    /// Creates the scanner.
    pub fn new(
        ferrox: FerroxApi,
        jupiter: Jupiter,
        units: MarketUnits,
        params: MarketParams,
        s: ArbSettings,
    ) -> Self {
        Self {
            ferrox,
            jupiter,
            units,
            params,
            s,
            pnl: 0,
            trades: 0,
            last_taken: [None, None],
        }
    }

    /// Records an evaluation: maybe a simulated trade, metrics, log line.
    /// `side` is the Ferrox book side the trade would consume.
    pub fn record(&mut self, e: &Evaluation, side: &[Level]) -> bool {
        let slot = usize::from(e.direction == Direction::BuyJupiterSellFerrox);
        let fresh = self.last_taken[slot].as_deref() != Some(side);
        let take = e.edge_bps >= i64::from(self.s.min_profit_bps) && fresh;
        if take {
            self.pnl += e.profit;
            self.trades += 1;
            self.last_taken[slot] = Some(side.to_vec());
        }
        let result = if take {
            "taken"
        } else if e.edge_bps >= i64::from(self.s.min_profit_bps) {
            "already_taken"
        } else {
            "below_threshold"
        };
        metrics::counter!(telemetry::ARB_EVALS, "direction" => e.direction.label(), "result" => result).increment(1);
        metrics::gauge!(telemetry::ARB_EDGE, "direction" => e.direction.label())
            .set(e.edge_bps as f64);
        let qd = u32::from(self.units.quote_decimals);
        metrics::gauge!(telemetry::ARB_PNL)
            .set(format_decimal(self.pnl, qd).parse().unwrap_or(f64::NAN));
        if take {
            info!(
                direction = e.direction.label(),
                profit = %format_decimal(e.profit, qd),
                edge_bps = e.edge_bps,
                total = %format_decimal(self.pnl, qd),
                "paper arbitrage taken"
            );
        }
        if let Some(path) = &self.s.log_file {
            let line = LogLine {
                ts: chrono_like_now(),
                direction: e.direction,
                lots: e.lots,
                cost: &format_decimal(e.cost, qd),
                proceeds: &format_decimal(e.proceeds, qd),
                tx_cost: &format_decimal(e.tx_cost, qd),
                profit: &format_decimal(e.profit, qd),
                edge_bps: e.edge_bps,
                taken: take,
                total_pnl: &format_decimal(self.pnl, qd),
            };
            let written = serde_json::to_string(&line)
                .map_err(std::io::Error::other)
                .and_then(|l| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .and_then(|mut f| writeln!(f, "{l}"))
                });
            if let Err(e) = written {
                warn!(error = %e, "arb log write failed");
            }
        }
        take
    }

    /// One poll of both directions.
    pub async fn poll(&mut self) -> Result<Vec<Evaluation>, ArbError> {
        let book = self.ferrox.book(100).await?;
        let base_atoms = self.units.base_atoms(self.s.size_lots);
        let jup_base = rescale(
            base_atoms,
            self.units.base_decimals,
            self.s.base_mint_decimals,
        );
        let to_ferrox_quote =
            |a: u128| rescale(a, self.s.quote_mint_decimals, self.units.quote_decimals);
        let slip = self.s.slippage_bps;
        let mut out = Vec::new();

        let sell = self
            .jupiter
            .quote(&self.s.base_mint, &self.s.quote_mint, jup_base, false, slip)
            .await?;
        match buy_ferrox(&book, self.s.size_lots, &self.params, to_ferrox_quote(sell.out_amount), self.s.tx_cost) {
            Some(e) => {
                self.record(&e, &book.asks);
                out.push(e);
            }
            None => metrics::counter!(telemetry::ARB_EVALS, "direction" => Direction::BuyFerroxSellJupiter.label(), "result" => "thin_book").increment(1),
        }

        let buy = self
            .jupiter
            .quote(&self.s.quote_mint, &self.s.base_mint, jup_base, true, slip)
            .await?;
        // What we pay is rounded up when precision is lost.
        let jup_in = rescale_ceil(
            buy.in_amount,
            self.s.quote_mint_decimals,
            self.units.quote_decimals,
        );
        match sell_ferrox(&book, self.s.size_lots, &self.params, jup_in, self.s.tx_cost) {
            Some(e) => {
                self.record(&e, &book.bids);
                out.push(e);
            }
            None => metrics::counter!(telemetry::ARB_EVALS, "direction" => Direction::BuyJupiterSellFerrox.label(), "result" => "thin_book").increment(1),
        }
        Ok(out)
    }

    /// Polls until `shutdown` resolves.
    pub async fn run(&mut self, shutdown: impl std::future::Future<Output = ()>) {
        tokio::pin!(shutdown);
        let mut tick = tokio::time::interval(self.s.interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = &mut shutdown => break,
            }
            if let Err(e) = self.poll().await {
                warn!(error = %e, "arbitrage poll failed");
            }
        }
        info!(trades = self.trades, pnl = %format_decimal(self.pnl, u32::from(self.units.quote_decimals)), "paper arbitrage stopped");
    }
}

/// Arbitrage poll failures.
#[derive(Debug, thiserror::Error)]
pub enum ArbError {
    /// Ferrox API.
    #[error(transparent)]
    Ferrox(#[from] ApiError),
    /// Jupiter API.
    #[error(transparent)]
    Jupiter(#[from] JupiterError),
}

fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    secs.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> MarketParams {
        MarketParams {
            base_lot_size: 1_000_000,
            quote_tick_size: 1,
            taker_fee_bps: 20,
            maker_fee_bps: 0,
        }
    }

    fn book() -> Book {
        Book {
            bids: vec![
                Level {
                    ticks: 56_900,
                    lots: 50,
                },
                Level {
                    ticks: 56_800,
                    lots: 100,
                },
            ],
            asks: vec![
                Level {
                    ticks: 57_000,
                    lots: 50,
                },
                Level {
                    ticks: 57_100,
                    lots: 100,
                },
            ],
        }
    }

    #[test]
    fn walks_levels_and_detects_thin_books() {
        assert_eq!(walk(&book().asks, 80, 1), Some(50 * 57_000 + 30 * 57_100));
        assert_eq!(walk(&book().asks, 151, 1), None);
        assert_eq!(rescale(1_000_000_000, 9, 6), 1_000_000);
        assert_eq!(rescale(5, 6, 9), 5_000);
        assert_eq!(rescale_ceil(1_000_001, 9, 6), 1_001);
    }

    #[test]
    fn profit_after_fees() {
        // Buy 80 lots (0.08 base) on Ferrox: 50 × 57_000 + 30 × 57_100 =
        // 4_563_000, plus the 20 bps fee 9_126 = 4_572_126. Jupiter pays
        // 4_600_000; tx cost 10_000 → profit 17_874 (39 bps).
        let e = buy_ferrox(&book(), 80, &params(), 4_600_000, 10_000).unwrap();
        assert_eq!(
            (e.cost, e.proceeds, e.profit),
            (4_572_126, 4_600_000, 17_874)
        );
        assert_eq!(e.edge_bps, 39);
        // Sell 50 lots on Ferrox: 2_845_000 − fee 5_690; Jupiter wants 2_800_000.
        let e = sell_ferrox(&book(), 50, &params(), 2_800_000, 10_000).unwrap();
        assert_eq!((e.proceeds, e.profit), (2_839_310, 29_310));
        // Unprofitable once Jupiter's price is worse.
        assert!(
            buy_ferrox(&book(), 80, &params(), 4_570_000, 10_000)
                .unwrap()
                .profit
                < 0
        );
    }

    #[test]
    fn same_book_is_not_taken_twice() {
        let api = FerroxApi::new(reqwest::Client::new(), "http://127.0.0.1:1", "m");
        let jup = Jupiter::new(reqwest::Client::new(), "http://127.0.0.1:1", None);
        let units = MarketUnits {
            base_lot_size: 1_000_000,
            quote_tick_size: 1,
            base_decimals: 9,
            quote_decimals: 6,
        };
        let s = ArbSettings {
            base_mint: "b".into(),
            base_mint_decimals: 9,
            quote_mint: "q".into(),
            quote_mint_decimals: 6,
            size_lots: 80,
            min_profit_bps: 10,
            tx_cost: 10_000,
            slippage_bps: 50,
            interval: Duration::from_secs(1),
            log_file: None,
        };
        let mut arb = PaperArb::new(api, jup, units, params(), s);
        let b = book();
        let e = buy_ferrox(&b, 80, &params(), 4_600_000, 10_000).unwrap();
        assert!(arb.record(&e, &b.asks));
        assert!(!arb.record(&e, &b.asks), "unchanged asks: already taken");
        let mut moved = b.asks.clone();
        moved[0].lots = 60;
        assert!(
            arb.record(&e, &moved),
            "the book changed: a new opportunity"
        );
        assert_eq!((arb.trades, arb.pnl), (2, 35_748));
        let poor = buy_ferrox(&b, 80, &params(), 4_570_000, 10_000).unwrap();
        assert!(!arb.record(&poor, &[]));
    }

    #[tokio::test]
    async fn queries_jupiter_and_parses_amounts() {
        use axum::extract::Query;
        use axum::routing::get;
        use std::collections::HashMap;
        let app = axum::Router::new().route(
            "/quote",
            get(|Query(q): Query<HashMap<String, String>>, headers: axum::http::HeaderMap| async move {
                assert_eq!(headers.get("x-api-key").unwrap(), "k");
                assert_eq!(q["swapMode"], "ExactOut");
                axum::Json(serde_json::json!({ "inAmount": "57010000", "outAmount": q["amount"], "priceImpactPct": "0" }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let j = Jupiter::new(
            reqwest::Client::new(),
            &format!("http://{addr}"),
            Some("k".to_string().into()),
        );
        let q = j
            .quote("usdc", "sol", 1_000_000_000, true, 50)
            .await
            .unwrap();
        assert_eq!(
            q,
            JupQuote {
                in_amount: 57_010_000,
                out_amount: 1_000_000_000
            }
        );
    }
}
