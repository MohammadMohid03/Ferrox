//! # Ferrox CLOB
//!
//! An on-chain central limit order book. Matching, fees and balance
//! accounting live in [`ferrox_core`]; this crate validates accounts, moves
//! tokens and persists state.
//!
//! Flow: `deposit` → `place_order` (matches, settles the taker, queues maker
//! events) → `consume_events` (crank settles makers) → `withdraw` /
//! `settle_funds`.

#![allow(unexpected_cfgs)]

use anchor_lang::prelude::*;

pub mod error;
pub mod events;
pub mod instructions;
pub mod state;
pub mod token;

use instructions::*;

declare_id!("859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5");

#[program]
pub mod ferrox_clob {
    use super::*;

    /// Creates a market, its vaults, and initialises the pre-allocated book
    /// sides and event queue.
    pub fn initialize_market<'info>(
        ctx: Context<'info, InitializeMarket<'info>>,
        args: InitializeMarketArgs,
    ) -> Result<()> {
        instructions::initialize_market::handle_initialize_market(ctx, args)
    }

    /// Creates the caller's open-orders account for a market.
    pub fn create_open_orders<'info>(ctx: Context<'info, CreateOpenOrders<'info>>) -> Result<()> {
        instructions::create_open_orders::handle_create_open_orders(ctx)
    }

    /// Moves tokens from the owner into the market's vaults.
    pub fn deposit<'info>(
        ctx: Context<'info, Deposit<'info>>,
        base_amount: u64,
        quote_amount: u64,
    ) -> Result<()> {
        instructions::funds::deposit(ctx, base_amount, quote_amount)
    }

    /// Moves free balance out to any token accounts the owner chooses.
    pub fn withdraw<'info>(
        ctx: Context<'info, Withdraw<'info>>,
        base_amount: u64,
        quote_amount: u64,
    ) -> Result<()> {
        instructions::funds::withdraw(ctx, base_amount, quote_amount)
    }

    /// Places a limit, post-only, IOC or FOK order.
    pub fn place_order<'info>(
        ctx: Context<'info, PlaceOrder<'info>>,
        args: PlaceOrderArgs,
    ) -> Result<()> {
        instructions::place_order::handle_place_order(ctx, args)
    }

    /// Cancels a resting order by order id.
    pub fn cancel_order<'info>(
        ctx: Context<'info, CancelOrder<'info>>,
        order_id: u128,
    ) -> Result<()> {
        instructions::cancel::by_order_id(ctx, order_id)
    }

    /// Cancels a resting order by client order id.
    pub fn cancel_order_by_client_id<'info>(
        ctx: Context<'info, CancelOrder<'info>>,
        client_order_id: u64,
    ) -> Result<()> {
        instructions::cancel::by_client_id(ctx, client_order_id)
    }

    /// Cancels up to `limit` resting orders.
    pub fn cancel_all<'info>(ctx: Context<'info, CancelOrder<'info>>, limit: u8) -> Result<()> {
        instructions::cancel::all(ctx, limit)
    }

    /// Permissionless crank: applies up to `limit` queued events.
    pub fn consume_events<'info>(
        ctx: Context<'info, ConsumeEvents<'info>>,
        limit: u16,
    ) -> Result<()> {
        instructions::consume_events::handle_consume_events(ctx, limit)
    }

    /// Permissionless: sends all free balances to the owner's token accounts.
    pub fn settle_funds<'info>(ctx: Context<'info, SettleFunds<'info>>) -> Result<()> {
        instructions::funds::settle_funds(ctx)
    }

    /// Authority only: transfers accrued fees out of the quote vault.
    pub fn collect_fees<'info>(ctx: Context<'info, CollectFees<'info>>) -> Result<()> {
        instructions::collect_fees::handle_collect_fees(ctx)
    }
}
