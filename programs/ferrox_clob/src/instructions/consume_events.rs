//! The permissionless settlement crank.
//!
//! Events are applied strictly in queue order. The caller passes the
//! open-orders accounts the next events refer to as writable remaining
//! accounts; processing stops at the first event whose account is missing,
//! so a crank can never skip or reorder settlement.
//!
//! An event is applied only to the remaining account whose address equals
//! the one recorded in the event, after checking it is writable, owned by
//! this program, carries the `OpenOrders` discriminator and belongs to this
//! market. A fake account therefore cannot receive another user's funds.
//!
//! CU note: validating every remaining account up front and batching
//! same-maker runs under one borrow was measured and rejected: it was ~11%
//! more expensive for interleaved makers (the common case). See
//! `docs/BENCHMARKS.md`.

use anchor_lang::prelude::*;
use ferrox_core::events::Event;

use crate::error::{ClobError, IntoAnchor};
use crate::events::EventsConsumed;
use crate::state::{EventQueueAccount, Market, OpenOrders};

#[derive(Accounts)]
pub struct ConsumeEvents<'info> {
    #[account(mut, has_one = event_queue)]
    pub market: Box<Account<'info, Market>>,

    #[account(mut)]
    pub event_queue: AccountLoader<'info, EventQueueAccount>,
}

pub fn handle_consume_events<'info>(
    ctx: Context<'info, ConsumeEvents<'info>>,
    limit: u16,
) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let params = ctx.accounts.market.params();
    let mut eq = ctx.accounts.event_queue.load_mut()?;
    let mut fees: u64 = 0;
    let mut processed: u16 = 0;

    while processed < limit {
        let Some(ev) = eq.queue.peek_front() else {
            break;
        };
        let target = Pubkey::new_from_array(ev.affected_owner().anchor()?);
        let Some(info) = ctx.remaining_accounts.iter().find(|a| a.key() == target) else {
            break;
        };
        require!(info.is_writable, ClobError::AccountNotWritable);
        let loader = AccountLoader::<OpenOrders>::try_from(info)?;
        let mut oo = loader.load_mut()?;
        require_keys_eq!(oo.market, market_key, ClobError::WrongMarket);
        match ev.decode().anchor()? {
            Event::Fill(fill) => {
                let fee = oo.state.apply_maker_fill(&params, fill).anchor()?;
                fees = fees.checked_add(fee).ok_or(ClobError::Overflow)?;
            }
            Event::Out(out) => oo.state.apply_out(&params, out).anchor()?,
        }
        drop(oo);
        eq.queue.pop_front().anchor()?;
        processed += 1;
    }

    // A crank that makes no progress on a non-empty queue is a client bug;
    // fail loudly so it does not silently burn fees.
    if processed == 0 && !eq.queue.is_empty() {
        return err!(ClobError::MissingOpenOrdersAccount);
    }

    let market = &mut ctx.accounts.market;
    market.fees_accrued = market
        .fees_accrued
        .checked_add(fees)
        .ok_or(ClobError::Overflow)?;
    emit!(EventsConsumed {
        market: market_key,
        count: processed,
        remaining: u32::try_from(eq.queue.len()).map_err(|_| ClobError::Overflow)?,
    });
    Ok(())
}
