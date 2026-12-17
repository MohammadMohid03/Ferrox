use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};
use ferrox_core::params::MarketParams;
use ferrox_core::units::Side;

use crate::error::{ClobError, IntoAnchor};
use crate::events::{emit_indexed, MarketInitialized};
use crate::instructions::place_order::now;
use crate::state::{
    BookSide, EventQueueAccount, Market, BASE_VAULT_SEED, DISCRIMINATOR_LEN, MARKET_AUTHORITY_SEED,
    MARKET_SEED, QUOTE_VAULT_SEED,
};
use crate::token::check_mint_extensions;

/// Numeric configuration of a new market.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitializeMarketArgs {
    /// Base atoms per lot.
    pub base_lot_size: u64,
    /// Quote atoms per lot per price tick.
    pub quote_tick_size: u64,
    /// Taker fee (bps, at most 1000).
    pub taker_fee_bps: u16,
    /// Maker fee (bps, at most the taker fee).
    pub maker_fee_bps: u16,
}

#[event_cpi]
#[derive(Accounts)]
pub struct InitializeMarket<'info> {
    /// Pays rent for the market and vaults.
    #[account(mut)]
    pub payer: Signer<'info>,

    /// Market admin; signs so nobody can create markets in its name.
    pub authority: Signer<'info>,

    #[account(
        init,
        payer = payer,
        space = DISCRIMINATOR_LEN + Market::INIT_SPACE,
        seeds = [MARKET_SEED, base_mint.key().as_ref(), quote_mint.key().as_ref(), authority.key().as_ref()],
        bump,
    )]
    pub market: Box<Account<'info, Market>>,

    /// CHECK: data-less PDA that owns the vaults; verified by seeds.
    #[account(seeds = [MARKET_AUTHORITY_SEED, market.key().as_ref()], bump)]
    pub market_authority: UncheckedAccount<'info>,

    /// Pre-allocated by the client, owned by this program, all zeros.
    #[account(zero)]
    pub bids: AccountLoader<'info, BookSide>,

    /// Pre-allocated by the client, owned by this program, all zeros.
    #[account(zero)]
    pub asks: AccountLoader<'info, BookSide>,

    /// Pre-allocated by the client, owned by this program, all zeros.
    #[account(zero)]
    pub event_queue: AccountLoader<'info, EventQueueAccount>,

    #[account(mint::token_program = base_token_program)]
    pub base_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(mint::token_program = quote_token_program)]
    pub quote_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        init,
        payer = payer,
        seeds = [BASE_VAULT_SEED, market.key().as_ref()],
        bump,
        token::mint = base_mint,
        token::authority = market_authority,
        token::token_program = base_token_program,
    )]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init,
        payer = payer,
        seeds = [QUOTE_VAULT_SEED, market.key().as_ref()],
        bump,
        token::mint = quote_mint,
        token::authority = market_authority,
        token::token_program = quote_token_program,
    )]
    pub quote_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    pub base_token_program: Interface<'info, TokenInterface>,
    pub quote_token_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

pub fn handle_initialize_market<'info>(
    ctx: Context<'info, InitializeMarket<'info>>,
    args: InitializeMarketArgs,
) -> Result<()> {
    let accs = &mut *ctx.accounts;
    let params = MarketParams {
        base_lot_size: args.base_lot_size,
        quote_tick_size: args.quote_tick_size,
        taker_fee_bps: args.taker_fee_bps,
        maker_fee_bps: args.maker_fee_bps,
    };
    params.validate().anchor()?;
    require_keys_neq!(
        accs.base_mint.key(),
        accs.quote_mint.key(),
        ClobError::SameMint
    );
    require!(
        accs.bids.key() != accs.asks.key()
            && accs.bids.key() != accs.event_queue.key()
            && accs.asks.key() != accs.event_queue.key(),
        ClobError::DuplicateBookAccount
    );
    require_eq!(
        accs.bids.as_ref().data_len(),
        BookSide::SPACE,
        ClobError::InvalidAccountSize
    );
    require_eq!(
        accs.asks.as_ref().data_len(),
        BookSide::SPACE,
        ClobError::InvalidAccountSize
    );
    require_eq!(
        accs.event_queue.as_ref().data_len(),
        EventQueueAccount::SPACE,
        ClobError::InvalidAccountSize
    );
    check_mint_extensions(&accs.base_mint)?;
    check_mint_extensions(&accs.quote_mint)?;

    let market_key = accs.market.key();
    for (loader, side) in [(&accs.bids, Side::Bid), (&accs.asks, Side::Ask)] {
        let mut book = loader.load_init()?;
        book.market = market_key;
        book.side = side as u8;
    }
    accs.event_queue.load_init()?.market = market_key;

    let market = &mut accs.market;
    market.set_inner(Market {
        authority: accs.authority.key(),
        base_mint: accs.base_mint.key(),
        quote_mint: accs.quote_mint.key(),
        base_vault: accs.base_vault.key(),
        quote_vault: accs.quote_vault.key(),
        bids: accs.bids.key(),
        asks: accs.asks.key(),
        event_queue: accs.event_queue.key(),
        base_lot_size: args.base_lot_size,
        quote_tick_size: args.quote_tick_size,
        taker_fee_bps: args.taker_fee_bps,
        maker_fee_bps: args.maker_fee_bps,
        base_decimals: accs.base_mint.decimals,
        quote_decimals: accs.quote_mint.decimals,
        fees_accrued: 0,
        fees_collected: 0,
        order_seq: 0,
        bump: ctx.bumps.market,
        authority_bump: ctx.bumps.market_authority,
        base_vault_bump: ctx.bumps.base_vault,
        quote_vault_bump: ctx.bumps.quote_vault,
    });

    emit_indexed(
        &accs.event_authority,
        &MarketInitialized {
            market: market_key,
            authority: market.authority,
            base_mint: market.base_mint,
            quote_mint: market.quote_mint,
            bids: market.bids,
            asks: market.asks,
            event_queue: market.event_queue,
            base_decimals: market.base_decimals,
            quote_decimals: market.quote_decimals,
            base_lot_size: market.base_lot_size,
            quote_tick_size: market.quote_tick_size,
            taker_fee_bps: market.taker_fee_bps,
            maker_fee_bps: market.maker_fee_bps,
            timestamp: now()?,
        },
    )?;
    Ok(())
}
