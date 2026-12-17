use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::error::ClobError;
use crate::events::FeesCollected;
use crate::state::{Market, MARKET_AUTHORITY_SEED};
use crate::token::transfer_from_vault;

#[derive(Accounts)]
pub struct CollectFees<'info> {
    pub authority: Signer<'info>,

    #[account(mut, has_one = authority, has_one = quote_vault, has_one = quote_mint)]
    pub market: Box<Account<'info, Market>>,

    /// CHECK: vault owner PDA; verified by seeds against the stored bump.
    #[account(seeds = [MARKET_AUTHORITY_SEED, market.key().as_ref()], bump = market.authority_bump)]
    pub market_authority: UncheckedAccount<'info>,

    #[account(mint::token_program = quote_token_program)]
    pub quote_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(mut)]
    pub quote_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut, token::mint = quote_mint, token::token_program = quote_token_program)]
    pub destination: Box<InterfaceAccount<'info, TokenAccount>>,

    pub quote_token_program: Interface<'info, TokenInterface>,
}

pub fn handle_collect_fees<'info>(ctx: Context<'info, CollectFees<'info>>) -> Result<()> {
    let accs = &mut *ctx.accounts;
    let amount = accs.market.fees_accrued;
    require!(amount > 0, ClobError::NoFeesToCollect);
    let market = &mut accs.market;
    market.fees_accrued = 0;
    market.fees_collected = market
        .fees_collected
        .checked_add(amount)
        .ok_or(ClobError::Overflow)?;
    let market_key = market.key();
    let bump = market.authority_bump;
    transfer_from_vault(
        &accs.quote_token_program,
        &accs.quote_vault,
        &accs.destination,
        &accs.quote_mint,
        &accs.market_authority,
        &market_key,
        bump,
        amount,
    )?;
    emit!(FeesCollected {
        market: market_key,
        amount,
    });
    Ok(())
}
