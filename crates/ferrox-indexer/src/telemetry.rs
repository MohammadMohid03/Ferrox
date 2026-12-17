//! Logging and Prometheus metrics.
//!
//! | Metric | Type | Meaning |
//! |---|---|---|
//! | `ferrox_indexer_head_slot` | gauge | Chain slot at the start of the last ingestion pass |
//! | `ferrox_indexer_synced_slot` | gauge | Every program transaction up to this slot is indexed |
//! | `ferrox_indexer_lag_slots` | gauge | `current slot − synced slot`, sampled every second |
//! | `ferrox_indexer_events_total{kind}` | counter | New events stored (use `rate()` for events/sec) |
//! | `ferrox_indexer_transactions_total{result}` | counter | `indexed`, `duplicate`, `failed_tx`, `no_events` |
//! | `ferrox_indexer_tx_apply_seconds` | histogram | Time to store one transaction |
//! | `ferrox_indexer_rpc_errors_total{op}` | counter | Failed RPC calls by operation |
//! | `ferrox_indexer_ingest_errors_total` | counter | Failed ingestion passes |
//! | `ferrox_indexer_inconsistencies_total{kind}` | counter | Events that reference unknown state |
//! | `ferrox_indexer_book_mismatched_orders{market}` | gauge | Orders that differ from the on-chain book in two consecutive checks |

use std::net::SocketAddr;

use metrics::{describe_counter, describe_gauge, describe_histogram, Unit};
use metrics_exporter_prometheus::{Matcher, PrometheusBuilder};

/// See the module table.
pub const HEAD_SLOT: &str = "ferrox_indexer_head_slot";
/// See the module table.
pub const SYNCED_SLOT: &str = "ferrox_indexer_synced_slot";
/// See the module table.
pub const LAG_SLOTS: &str = "ferrox_indexer_lag_slots";
/// See the module table.
pub const EVENTS: &str = "ferrox_indexer_events_total";
/// See the module table.
pub const TRANSACTIONS: &str = "ferrox_indexer_transactions_total";
/// See the module table.
pub const TX_APPLY_SECONDS: &str = "ferrox_indexer_tx_apply_seconds";
/// See the module table.
pub const RPC_ERRORS: &str = "ferrox_indexer_rpc_errors_total";
/// See the module table.
pub const INGEST_ERRORS: &str = "ferrox_indexer_ingest_errors_total";
/// See the module table.
pub const INCONSISTENCIES: &str = "ferrox_indexer_inconsistencies_total";
/// See the module table.
pub const BOOK_MISMATCHES: &str = "ferrox_indexer_book_mismatched_orders";

/// Starts the Prometheus exporter on `addr` (`GET /metrics`).
pub fn install_metrics(addr: SocketAddr) -> anyhow::Result<()> {
    PrometheusBuilder::new()
        .with_http_listener(addr)
        .set_buckets_for_metric(
            Matcher::Full(TX_APPLY_SECONDS.to_string()),
            &[0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0],
        )?
        .install()?;
    describe_gauge!(
        HEAD_SLOT,
        "Chain slot at the start of the last ingestion pass"
    );
    describe_gauge!(
        SYNCED_SLOT,
        "All program transactions up to this slot are indexed"
    );
    describe_gauge!(LAG_SLOTS, "Current slot minus synced slot");
    describe_counter!(EVENTS, "New indexed events stored, by kind");
    describe_counter!(TRANSACTIONS, "Program transactions processed, by result");
    describe_histogram!(
        TX_APPLY_SECONDS,
        Unit::Seconds,
        "Time to store one transaction"
    );
    describe_counter!(RPC_ERRORS, "Failed RPC calls, by operation");
    describe_counter!(INGEST_ERRORS, "Failed ingestion passes");
    describe_counter!(
        INCONSISTENCIES,
        "Events referencing state the indexer does not have"
    );
    describe_gauge!(
        BOOK_MISMATCHES,
        "Orders differing from the on-chain book in two consecutive checks"
    );
    Ok(())
}

/// Initialises `tracing` (filter from `RUST_LOG`, default `info`).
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
