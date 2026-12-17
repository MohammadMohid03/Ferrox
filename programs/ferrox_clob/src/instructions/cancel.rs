//! `cancel_order`, `cancel_order_by_client_id` and `cancel_all`.
//!
//! Only the owner can cancel, and only orders recorded in their own
//! open-orders slots. An order that was filled but whose event has not been
//! cranked yet is no longer on the book, so cancelling it fails with
//! `OrderNotFound` (single cancel) or is skipped (`cancel_all`); its funds
//! settle when the crank processes the fill.

use anchor_lang::prelude::*;
use ferrox_core::matching::cancel_order;
use ferrox_core::units::{BaseLots, OrderId, Side};
use ferrox_core::CoreError;

use crate::error::{ClobError, IntoAnchor};
use crate::events::{cancel_reason, emit_indexed, OrdersCancelled, RemovedOrder};
use crate::instructions::place_order::now;
use crate::state::{BookSide, Market, OpenOrders, OPEN_ORDERS_SEED};

#[event_cpi]
#[derive(Accounts)]
pub struct CancelOrder<'info> {
    pub owner: Signer<'info>,

    #[account(has_one = bids, has_one = asks)]
    pub market: Box<Account<'info, Market>>,

    #[account(
        mut,
        seeds = [OPEN_ORDERS_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump = open_orders.load()?.bump,
        has_one = owner,
        has_one = market,
    )]
    pub open_orders: AccountLoader<'info, OpenOrders>,

    #[account(mut)]
    pub bids: AccountLoader<'info, BookSide>,

    #[account(mut)]
    pub asks: AccountLoader<'info, BookSide>,
}

/// Removes the order in `slot_idx` from the book and releases its funds.
fn cancel_slot(
    accs: &CancelOrder<'_>,
    oo: &mut OpenOrders,
    slot_idx: usize,
) -> core::result::Result<RemovedOrder, CoreError> {
    let slot = oo.state.slots[slot_idx];
    let side = slot.side()?;
    let order_id = OrderId::from(slot.order_id);
    let owner = accs.open_orders.key().to_bytes();
    let leaf = match side {
        Side::Bid => {
            let mut book = accs
                .bids
                .load_mut()
                .map_err(|_| CoreError::InvariantViolation)?;
            cancel_order(&mut book.tree, order_id, &owner)?
        }
        Side::Ask => {
            let mut book = accs
                .asks
                .load_mut()
                .map_err(|_| CoreError::InvariantViolation)?;
            cancel_order(&mut book.tree, order_id, &owner)?
        }
    };
    let params = accs.market.params();
    oo.state
        .apply_cancel(&params, side, order_id, BaseLots(leaf.quantity))?;
    Ok(RemovedOrder {
        open_orders: accs.open_orders.key(),
        order_id: order_id.0,
        client_order_id: slot.client_order_id,
        side: side as u8,
        base_lots: leaf.quantity,
        reason: cancel_reason::OWNER,
    })
}

/// Emits one batched [`OrdersCancelled`] for the indexer.
fn emit_cancelled(accs: &CancelOrder<'_>, orders: Vec<RemovedOrder>) -> Result<()> {
    emit_indexed(
        &accs.event_authority,
        &OrdersCancelled {
            market: accs.market.key(),
            timestamp: now()?,
            orders,
        },
    )
}

pub fn by_order_id<'info>(ctx: Context<'info, CancelOrder<'info>>, order_id: u128) -> Result<()> {
    let accs = &*ctx.accounts;
    let mut oo = accs.open_orders.load_mut()?;
    let idx = oo
        .state
        .slot_by_order_id(OrderId(order_id))
        .ok_or(ClobError::OrderNotFound)?;
    let removed = cancel_slot(accs, &mut oo, idx).anchor()?;
    drop(oo);
    emit_cancelled(accs, vec![removed])
}

pub fn by_client_id<'info>(
    ctx: Context<'info, CancelOrder<'info>>,
    client_order_id: u64,
) -> Result<()> {
    let accs = &*ctx.accounts;
    let mut oo = accs.open_orders.load_mut()?;
    let idx = oo
        .state
        .slot_by_client_id(client_order_id)
        .ok_or(ClobError::OrderNotFound)?;
    let removed = cancel_slot(accs, &mut oo, idx).anchor()?;
    drop(oo);
    emit_cancelled(accs, vec![removed])
}

/// Cancels up to `limit` resting orders; orders awaiting the crank are
/// skipped rather than failing the whole instruction.
pub fn all<'info>(ctx: Context<'info, CancelOrder<'info>>, limit: u8) -> Result<()> {
    let accs = &*ctx.accounts;
    let mut oo = accs.open_orders.load_mut()?;
    let mut cancelled = Vec::with_capacity(usize::from(limit).min(oo.state.slots.len()));
    for idx in 0..oo.state.slots.len() {
        if cancelled.len() >= usize::from(limit) {
            break;
        }
        if !oo.state.slots[idx].used() {
            continue;
        }
        match cancel_slot(accs, &mut oo, idx) {
            Ok(removed) => cancelled.push(removed),
            Err(CoreError::OrderNotFound) => {}
            Err(e) => return Err(error!(ClobError::from(e))),
        }
    }
    drop(oo);
    // Nothing to report when nothing was cancelled; skip the CPI.
    if cancelled.is_empty() {
        return Ok(());
    }
    emit_cancelled(accs, cancelled)
}
