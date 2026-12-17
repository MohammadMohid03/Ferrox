//! `deposit`, `withdraw` and `settle_funds`.
//!
//! All three follow checks-effects-interactions: the open-orders balance is
//! updated before the token CPI. The CPI targets only the SPL Token or
//! Token-2022 program, and mints with transfer hooks are rejected at market
//! creation, so no third-party code runs during a transfer.

use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::error::{ClobError, IntoAnchor};
use crate::events::FundsMoved;
use crate::state::{Market, OpenOrders, MARKET_AUTHORITY_SEED, OPEN_ORDERS_SEED};
use crate::token::{transfer_from_vault, transfer_to_vault};

const KIND_DEPOSIT: u8 = 0;
const KIND_WITHDRAW: u8 = 1;
const KIND_SETTLE: u8 = 2;

/// Accounts shared by every instruction that moves tokens.
#[derive(Accounts)]
pub struct MarketTokens<'info> {
    #[account(
        has_one = base_mint,
        has_one = quote_mint,
        has_one = base_vault,
        has_one = quote_vault,
    )]
    pub market: Box<Account<'info, Market>>,

    /// CHECK: vault owner PDA; verified by seeds against the stored bump.
    #[account(seeds = [MARKET_AUTHORITY_SEED, market.key().as_ref()], bump = market.authority_bump)]
    pub market_authority: UncheckedAccount<'info>,

    #[account(mint::token_program = base_token_program)]
    pub base_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(mint::token_program = quote_token_program)]
    pub quote_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(mut)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut)]
    pub quote_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    pub base_token_program: Interface<'info, TokenInterface>,
    pub quote_token_program: Interface<'info, TokenInterface>,
}

#[derive(Accounts)]
pub struct Deposit<'info> {
    pub owner: Signer<'info>,

    pub tokens: MarketTokens<'info>,

    #[account(
        mut,
        seeds = [OPEN_ORDERS_SEED, tokens.market.key().as_ref(), owner.key().as_ref()],
        bump = open_orders.load()?.bump,
        has_one = owner,
    )]
    pub open_orders: AccountLoader<'info, OpenOrders>,

    #[account(mut, token::mint = tokens.base_mint, token::token_program = tokens.base_token_program)]
    pub user_base: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut, token::mint = tokens.quote_mint, token::token_program = tokens.quote_token_program)]
    pub user_quote: Box<InterfaceAccount<'info, TokenAccount>>,
}

pub fn deposit<'info>(
    ctx: Context<'info, Deposit<'info>>,
    base_amount: u64,
    quote_amount: u64,
) -> Result<()> {
    require!(base_amount > 0 || quote_amount > 0, ClobError::ZeroAmount);
    let accs = &ctx.accounts;
    accs.open_orders
        .load_mut()?
        .state
        .deposit(base_amount, quote_amount)
        .anchor()?;
    let t = &accs.tokens;
    transfer_to_vault(
        &t.base_token_program,
        &accs.user_base,
        &t.base_vault,
        &t.base_mint,
        &accs.owner,
        base_amount,
    )?;
    transfer_to_vault(
        &t.quote_token_program,
        &accs.user_quote,
        &t.quote_vault,
        &t.quote_mint,
        &accs.owner,
        quote_amount,
    )?;
    emit!(FundsMoved {
        market: t.market.key(),
        open_orders: accs.open_orders.key(),
        kind: KIND_DEPOSIT,
        base_amount,
        quote_amount,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct Withdraw<'info> {
    pub owner: Signer<'info>,

    pub tokens: MarketTokens<'info>,

    #[account(
        mut,
        seeds = [OPEN_ORDERS_SEED, tokens.market.key().as_ref(), owner.key().as_ref()],
        bump = open_orders.load()?.bump,
        has_one = owner,
    )]
    pub open_orders: AccountLoader<'info, OpenOrders>,

    /// Any base token account; the owner chooses where funds go.
    #[account(mut, token::mint = tokens.base_mint, token::token_program = tokens.base_token_program)]
    pub destination_base: Box<InterfaceAccount<'info, TokenAccount>>,

    /// Any quote token account; the owner chooses where funds go.
    #[account(mut, token::mint = tokens.quote_mint, token::token_program = tokens.quote_token_program)]
    pub destination_quote: Box<InterfaceAccount<'info, TokenAccount>>,
}

pub fn withdraw<'info>(
    ctx: Context<'info, Withdraw<'info>>,
    base_amount: u64,
    quote_amount: u64,
) -> Result<()> {
    require!(base_amount > 0 || quote_amount > 0, ClobError::ZeroAmount);
    let accs = &ctx.accounts;
    accs.open_orders
        .load_mut()?
        .state
        .withdraw(base_amount, quote_amount)
        .anchor()?;
    pay_out(
        &accs.tokens,
        &accs.destination_base,
        &accs.destination_quote,
        base_amount,
        quote_amount,
    )?;
    emit!(FundsMoved {
        market: accs.tokens.market.key(),
        open_orders: accs.open_orders.key(),
        kind: KIND_WITHDRAW,
        base_amount,
        quote_amount,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct SettleFunds<'info> {
    /// Anyone may crank settlement; funds can only go to the owner.
    pub tokens: MarketTokens<'info>,

    /// CHECK: only compared against `open_orders.owner` and the destination
    /// token accounts' authority.
    pub owner: UncheckedAccount<'info>,

    #[account(
        mut,
        seeds = [OPEN_ORDERS_SEED, tokens.market.key().as_ref(), owner.key().as_ref()],
        bump = open_orders.load()?.bump,
        has_one = owner,
    )]
    pub open_orders: AccountLoader<'info, OpenOrders>,

    #[account(
        mut,
        token::mint = tokens.base_mint,
        token::authority = owner,
        token::token_program = tokens.base_token_program,
    )]
    pub owner_base: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        mut,
        token::mint = tokens.quote_mint,
        token::authority = owner,
        token::token_program = tokens.quote_token_program,
    )]
    pub owner_quote: Box<InterfaceAccount<'info, TokenAccount>>,
}

pub fn settle_funds<'info>(ctx: Context<'info, SettleFunds<'info>>) -> Result<()> {
    let accs = &ctx.accounts;
    let (base_amount, quote_amount) = {
        let mut oo = accs.open_orders.load_mut()?;
        let amounts = (oo.state.base_free, oo.state.quote_free);
        oo.state.withdraw(amounts.0, amounts.1).anchor()?;
        amounts
    };
    pay_out(
        &accs.tokens,
        &accs.owner_base,
        &accs.owner_quote,
        base_amount,
        quote_amount,
    )?;
    emit!(FundsMoved {
        market: accs.tokens.market.key(),
        open_orders: accs.open_orders.key(),
        kind: KIND_SETTLE,
        base_amount,
        quote_amount,
    });
    Ok(())
}

fn pay_out<'info>(
    t: &MarketTokens<'info>,
    to_base: &InterfaceAccount<'info, TokenAccount>,
    to_quote: &InterfaceAccount<'info, TokenAccount>,
    base_amount: u64,
    quote_amount: u64,
) -> Result<()> {
    let market = t.market.key();
    transfer_from_vault(
        &t.base_token_program,
        &t.base_vault,
        to_base,
        &t.base_mint,
        &t.market_authority,
        &market,
        t.market.authority_bump,
        base_amount,
    )?;
    transfer_from_vault(
        &t.quote_token_program,
        &t.quote_vault,
        to_quote,
        &t.quote_mint,
        &t.market_authority,
        &market,
        t.market.authority_bump,
        quote_amount,
    )
}
