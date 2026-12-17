//! # ferrox-core
//!
//! The order book engine shared by the Ferrox on-chain program and its
//! off-chain services. Everything here is plain integer arithmetic over
//! `bytemuck::Pod` data, so the exact same code runs inside the Solana VM,
//! in property tests, in benchmarks and in fuzzers.
//!
//! - [`units`]: `PriceTicks`, `BaseLots`, `OrderId`, `Side`.
//! - [`params`]: market parameters, fixed-point notional and fee math.
//! - [`critbit`]: the fixed-capacity crit-bit tree holding one book side.
//! - [`events`]: the fill/out event ring buffer.
//! - [`open_orders`]: per-user balances and order slots.
//! - [`matching`]: the atomic two-pass matching engine.

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![warn(clippy::pedantic)]
#![allow(clippy::module_name_repetitions, clippy::missing_errors_doc)]

pub mod critbit;
pub mod error;
pub mod events;
#[cfg(feature = "idl-build")]
mod idl;
pub mod matching;
pub mod open_orders;
pub mod params;
pub mod units;

pub use error::{CoreError, CoreResult};
