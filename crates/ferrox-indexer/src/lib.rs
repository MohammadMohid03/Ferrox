//! Ferrox event indexer.
//!
//! Reads the CLOB program's self-CPI events from Solana RPC and maintains
//! `markets`, `orders`, `fills`, `candles` and `book_updates` in PostgreSQL.
//! See `docs/ARCHITECTURE.md` for the data flow.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod candles;
pub mod config;
pub mod decode;
pub mod ingest;
pub mod reconcile;
pub mod source;
pub mod store;
pub mod telemetry;

/// Migrations shared with the API and tests.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");
