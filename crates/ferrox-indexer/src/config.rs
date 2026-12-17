//! Command-line / environment configuration.
//!
//! Every flag can also be set through the environment variable shown in
//! `--help`. The database URL can contain a password, so it is held as a
//! [`SecretString`] and never printed.

use std::net::SocketAddr;

use anchor_lang::prelude::Pubkey;
use clap::{Parser, ValueEnum};
use secrecy::SecretString;
use solana_commitment_config::CommitmentConfig;

/// Commitment level to index at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Commitment {
    /// Voted on by a supermajority. Fast; a confirmed block is very rarely
    /// rolled back (see docs/ARCHITECTURE.md).
    Confirmed,
    /// Rooted. About 13 seconds behind.
    Finalized,
}

impl From<Commitment> for CommitmentConfig {
    fn from(c: Commitment) -> Self {
        match c {
            Commitment::Confirmed => CommitmentConfig::confirmed(),
            Commitment::Finalized => CommitmentConfig::finalized(),
        }
    }
}

/// Ferrox event indexer.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Config {
    /// JSON-RPC endpoint.
    #[arg(long, env = "FERROX_RPC_URL", default_value = "http://127.0.0.1:8899")]
    pub rpc_url: String,

    /// WebSocket endpoint (log subscription wake-ups).
    #[arg(long, env = "FERROX_WS_URL", default_value = "ws://127.0.0.1:8900")]
    pub ws_url: String,

    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: SecretString,

    /// Program to index.
    #[arg(long, env = "FERROX_PROGRAM_ID", default_value_t = ferrox_client::PROGRAM_ID)]
    pub program_id: Pubkey,

    /// Commitment level.
    #[arg(long, env = "FERROX_COMMITMENT", value_enum, default_value_t = Commitment::Confirmed)]
    pub commitment: Commitment,

    /// On a first run (empty database), skip history before this slot.
    #[arg(long, env = "FERROX_START_SLOT", default_value_t = 0)]
    pub start_slot: u64,

    /// Poll interval when no log notification arrives (ms).
    #[arg(long, env = "FERROX_POLL_INTERVAL_MS", default_value_t = 2_000)]
    pub poll_interval_ms: u64,

    /// Transactions fetched concurrently.
    #[arg(long, env = "FERROX_FETCH_CONCURRENCY", default_value_t = 8)]
    pub fetch_concurrency: usize,

    /// Prometheus exporter address.
    #[arg(long, env = "FERROX_METRICS_ADDR", default_value = "0.0.0.0:9100")]
    pub metrics_addr: SocketAddr,

    /// Seconds between book reconciliations (0 disables).
    #[arg(long, env = "FERROX_RECONCILE_SECS", default_value_t = 30)]
    pub reconcile_secs: u64,

    /// Hours of book updates to keep for WebSocket clients.
    #[arg(long, env = "FERROX_BOOK_UPDATE_RETENTION_HOURS", default_value_t = 24)]
    pub book_update_retention_hours: i32,

    /// Log as JSON lines.
    #[arg(long, env = "FERROX_LOG_JSON")]
    pub log_json: bool,
}
