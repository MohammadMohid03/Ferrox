use anchor_lang::prelude::*;

use crate::state::{Market, OpenOrders, OPEN_ORDERS_SEED};

#[derive(Accounts)]
pub struct CreateOpenOrders<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,

    /// Wallet that will control the account.
    pub owner: Signer<'info>,

    pub market: Box<Account<'info, Market>>,

    #[account(
        init,
        payer = payer,
        space = OpenOrders::SPACE,
        seeds = [OPEN_ORDERS_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump,
    )]
    pub open_orders: AccountLoader<'info, OpenOrders>,

    pub system_program: Program<'info, System>,
}

pub fn handle_create_open_orders<'info>(
    ctx: Context<'info, CreateOpenOrders<'info>>,
) -> Result<()> {
    let mut oo = ctx.accounts.open_orders.load_init()?;
    oo.owner = ctx.accounts.owner.key();
    oo.market = ctx.accounts.market.key();
    oo.bump = ctx.bumps.open_orders;
    Ok(())
}
