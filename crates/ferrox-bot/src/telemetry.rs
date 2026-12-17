//! Prometheus metrics and tracing setup.
//!
//! | Metric | Type | Meaning |
//! |---|---|---|
//! | `ferrox_bot_quotes_placed_total{side}` | counter | Quotes sent (live) or posted (paper) |
//! | `ferrox_bot_quoted_lots_total{side}` | counter | Lots quoted |
//! | `ferrox_bot_fills_total{side}` | counter | Fills of our quotes |
//! | `ferrox_bot_filled_lots_total{side}` | counter | Lots filled |
//! | `ferrox_bot_fill_rate` | gauge | Filled lots / quoted lots |
//! | `ferrox_bot_inventory_lots` | gauge | Base inventory minus target |
//! | `ferrox_bot_pnl` | gauge | PnL marked to the reference (quote units) |
//! | `ferrox_bot_drawdown` | gauge | Fall from peak PnL (quote units) |
//! | `ferrox_bot_reference_price` | gauge | Reference price (quote per base) |
//! | `ferrox_bot_halts_total{reason}` | counter | Risk halts |
//! | `ferrox_bot_tx_total{result}` | counter | Transaction outcomes |
//! | `ferrox_bot_tx_seconds{result}` | histogram | Submit-to-outcome latency |
//! | `ferrox_bot_priority_fee` | gauge | Last priority fee (micro-lamports/CU) |
//! | `ferrox_bot_arb_evaluations_total{direction,result}` | counter | Arbitrage checks |
//! | `ferrox_bot_arb_best_edge_bps{direction}` | gauge | Last edge after costs |
//! | `ferrox_bot_arb_pnl` | gauge | Simulated arbitrage PnL (quote units) |
//!
//! Floats appear only here, for display; no decision reads them back.

use std::net::SocketAddr;

use metrics_exporter_prometheus::{Matcher, PrometheusBuilder};

/// See the module table.
pub const QUOTES: &str = "ferrox_bot_quotes_placed_total";
/// See the module table.
pub const QUOTED_LOTS: &str = "ferrox_bot_quoted_lots_total";
/// See the module table.
pub const FILLS: &str = "ferrox_bot_fills_total";
/// See the module table.
pub const FILLED_LOTS: &str = "ferrox_bot_filled_lots_total";
/// See the module table.
pub const FILL_RATE: &str = "ferrox_bot_fill_rate";
/// See the module table.
pub const INVENTORY: &str = "ferrox_bot_inventory_lots";
/// See the module table.
pub const PNL: &str = "ferrox_bot_pnl";
/// See the module table.
pub const DRAWDOWN: &str = "ferrox_bot_drawdown";
/// See the module table.
pub const REFERENCE: &str = "ferrox_bot_reference_price";
/// See the module table.
pub const HALTS: &str = "ferrox_bot_halts_total";
/// See the module table.
pub const TX: &str = "ferrox_bot_tx_total";
/// See the module table.
pub const TX_SECONDS: &str = "ferrox_bot_tx_seconds";
/// See the module table.
pub const PRIORITY_FEE: &str = "ferrox_bot_priority_fee";
/// See the module table.
pub const ARB_EVALS: &str = "ferrox_bot_arb_evaluations_total";
/// See the module table.
pub const ARB_EDGE: &str = "ferrox_bot_arb_best_edge_bps";
/// See the module table.
pub const ARB_PNL: &str = "ferrox_bot_arb_pnl";

/// Starts the Prometheus exporter on `addr`.
pub fn install_metrics(addr: SocketAddr) -> anyhow::Result<()> {
    PrometheusBuilder::new()
        .with_http_listener(addr)
        .set_buckets_for_metric(
            Matcher::Full(TX_SECONDS.into()),
            &[0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0],
        )?
        .install()?;
    Ok(())
}

/// Initializes tracing (`RUST_LOG`, default `info`).
pub fn init_tracing(json: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
}
