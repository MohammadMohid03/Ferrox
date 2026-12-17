//! Account layouts and PDA seeds.
//!
//! | Account            | Kind                | Address                                             |
//! |--------------------|---------------------|-----------------------------------------------------|
//! | [`Market`]         | Borsh, PDA          | `["market", base_mint, quote_mint, authority]`      |
//! | market authority   | PDA, no data        | `["market_authority", market]`                      |
//! | base / quote vault | SPL token, PDA      | `["base_vault", market]` / `["quote_vault", market]`|
//! | [`BookSide`]       | zero-copy, keypair  | stored in `Market`, checked with `has_one`          |
//! | [`EventQueueAccount`] | zero-copy, keypair | stored in `Market`, checked with `has_one`        |
//! | [`OpenOrders`]     | zero-copy, PDA      | `["open_orders", market, owner]`                    |
//!
//! Book sides and the event queue exceed the 10 KiB a program may allocate
//! through CPI, so the client creates them with `system_program::create_account`
//! (owner = this program) in the same transaction as `initialize_market`,
//! which accepts only all-zero (never initialised) accounts of the exact size.

use anchor_lang::prelude::*;
use ferrox_core::critbit::CritbitTree;
use ferrox_core::events::EventQueue;
use ferrox_core::open_orders::OpenOrdersState;
use ferrox_core::params::MarketParams;

/// Seed prefix of [`Market`].
pub const MARKET_SEED: &[u8] = b"market";
/// Seed prefix of the vault-owning authority PDA.
pub const MARKET_AUTHORITY_SEED: &[u8] = b"market_authority";
/// Seed prefix of the base vault.
pub const BASE_VAULT_SEED: &[u8] = b"base_vault";
/// Seed prefix of the quote vault.
pub const QUOTE_VAULT_SEED: &[u8] = b"quote_vault";
/// Seed prefix of [`OpenOrders`].
pub const OPEN_ORDERS_SEED: &[u8] = b"open_orders";

/// Anchor account discriminator length.
pub const DISCRIMINATOR_LEN: usize = 8;

/// Market configuration and accounting.
#[account]
#[derive(InitSpace, Debug)]
pub struct Market {
    /// Admin allowed to collect fees.
    pub authority: Pubkey,
    /// Base mint.
    pub base_mint: Pubkey,
    /// Quote mint.
    pub quote_mint: Pubkey,
    /// Base vault (PDA token account).
    pub base_vault: Pubkey,
    /// Quote vault (PDA token account).
    pub quote_vault: Pubkey,
    /// Bid side.
    pub bids: Pubkey,
    /// Ask side.
    pub asks: Pubkey,
    /// Event queue.
    pub event_queue: Pubkey,
    /// Base atoms per lot.
    pub base_lot_size: u64,
    /// Quote atoms per lot per tick.
    pub quote_tick_size: u64,
    /// Taker fee in basis points.
    pub taker_fee_bps: u16,
    /// Maker fee in basis points.
    pub maker_fee_bps: u16,
    /// Base mint decimals (for `transfer_checked`).
    pub base_decimals: u8,
    /// Quote mint decimals (for `transfer_checked`).
    pub quote_decimals: u8,
    /// Fees accrued and not yet collected, in quote atoms.
    pub fees_accrued: u64,
    /// Fees collected over the market's lifetime, in quote atoms.
    pub fees_collected: u64,
    /// Next order sequence number (makes order ids unique).
    pub order_seq: u64,
    /// Market PDA bump.
    pub bump: u8,
    /// Market authority PDA bump.
    pub authority_bump: u8,
    /// Base vault PDA bump.
    pub base_vault_bump: u8,
    /// Quote vault PDA bump.
    pub quote_vault_bump: u8,
}

impl Market {
    /// The numeric parameters as the engine expects them.
    #[must_use]
    pub fn params(&self) -> MarketParams {
        MarketParams {
            base_lot_size: self.base_lot_size,
            quote_tick_size: self.quote_tick_size,
            taker_fee_bps: self.taker_fee_bps,
            maker_fee_bps: self.maker_fee_bps,
        }
    }
}

/// One side of the order book.
#[account(zero_copy)]
pub struct BookSide {
    /// Owning market.
    pub market: Pubkey,
    /// 0 = bids, 1 = asks.
    pub side: u8,
    /// Explicit padding to 8-byte alignment.
    pub _padding: [u8; 7],
    /// Resting orders.
    pub tree: CritbitTree,
}

impl BookSide {
    /// Exact account size including the discriminator.
    pub const SPACE: usize = DISCRIMINATOR_LEN + core::mem::size_of::<Self>();
}

/// Fill/out events awaiting the crank.
#[account(zero_copy)]
pub struct EventQueueAccount {
    /// Owning market.
    pub market: Pubkey,
    /// The ring buffer.
    pub queue: EventQueue,
}

impl EventQueueAccount {
    /// Exact account size including the discriminator.
    pub const SPACE: usize = DISCRIMINATOR_LEN + core::mem::size_of::<Self>();
}

/// A user's balances and resting orders on one market.
#[account(zero_copy)]
pub struct OpenOrders {
    /// Wallet that controls this account.
    pub owner: Pubkey,
    /// Market this account trades on.
    pub market: Pubkey,
    /// PDA bump.
    pub bump: u8,
    /// Explicit padding to 8-byte alignment.
    pub _padding: [u8; 7],
    /// Balances and order slots.
    pub state: OpenOrdersState,
}

impl OpenOrders {
    /// Exact account size including the discriminator.
    pub const SPACE: usize = DISCRIMINATOR_LEN + core::mem::size_of::<Self>();
}

const _: () = assert!(core::mem::size_of::<BookSide>() == 40 + core::mem::size_of::<CritbitTree>());
const _: () =
    assert!(core::mem::size_of::<OpenOrders>() == 72 + core::mem::size_of::<OpenOrdersState>());
