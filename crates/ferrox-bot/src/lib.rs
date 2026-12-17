//! Ferrox trading bot: a market maker and a paper arbitrage scanner.
//!
//! **Devnet / localnet / paper only.** The bot verifies the cluster's
//! genesis hash before it can sign anything ([`guard`]), and arbitrage
//! never sends transactions at all.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod api;
pub mod arb;
pub mod config;
pub mod exec;
pub mod guard;
pub mod live;
pub mod mm;
pub mod paper;
pub mod price;
pub mod risk;
pub mod rpc;
pub mod strategy;
pub mod telemetry;
pub mod units;
