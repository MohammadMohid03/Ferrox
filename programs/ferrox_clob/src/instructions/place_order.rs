use anchor_lang::prelude::*;
use ferrox_core::events::Event;
use ferrox_core::matching::{match_order, NewOrder, OrderType, SelfTradeBehavior, TakerInfo};
use ferrox_core::units::{BaseLots, PriceTicks, Side};

use crate::error::{ClobError, IntoAnchor};
use crate::events::{cancel_reason, emit_indexed, FillRecord, OrderPlaced, RemovedOrder};
use crate::state::{BookSide, EventQueueAccount, Market, OpenOrders, OPEN_ORDERS_SEED};

/// Order side argument.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideArg {
    /// Buy base.
    Bid,
    /// Sell base.
    Ask,
}

impl From<SideArg> for Side {
    fn from(s: SideArg) -> Self {
        match s {
            SideArg::Bid => Side::Bid,
            SideArg::Ask => Side::Ask,
        }
    }
}

/// Order type argument.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderTypeArg {
    /// Match, then rest the remainder.
    Limit,
    /// Rest only; fail if it would match.
    PostOnly,
    /// Match, drop the remainder.
    ImmediateOrCancel,
    /// Match fully or fail.
    FillOrKill,
}

impl From<OrderTypeArg> for OrderType {
    fn from(t: OrderTypeArg) -> Self {
        match t {
            OrderTypeArg::Limit => OrderType::Limit,
            OrderTypeArg::PostOnly => OrderType::PostOnly,
            OrderTypeArg::ImmediateOrCancel => OrderType::ImmediateOrCancel,
            OrderTypeArg::FillOrKill => OrderType::FillOrKill,
        }
    }
}

/// Self-trade prevention argument.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelfTradeArg {
    /// Cancel the resting order and keep matching.
    CancelResting,
    /// Stop matching and drop the remainder.
    CancelTaking,
    /// Fail the transaction.
    AbortTransaction,
}

impl From<SelfTradeArg> for SelfTradeBehavior {
    fn from(s: SelfTradeArg) -> Self {
        match s {
            SelfTradeArg::CancelResting => SelfTradeBehavior::CancelResting,
            SelfTradeArg::CancelTaking => SelfTradeBehavior::CancelTaking,
            SelfTradeArg::AbortTransaction => SelfTradeBehavior::AbortTransaction,
        }
    }
}

/// Arguments of `place_order`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceOrderArgs {
    /// Bid or ask.
    pub side: SideArg,
    /// Limit price in ticks.
    pub limit_price: u64,
    /// Quantity in base lots.
    pub max_base_lots: u64,
    /// Order type.
    pub order_type: OrderTypeArg,
    /// Self-trade prevention.
    pub self_trade: SelfTradeArg,
    /// Client order id.
    pub client_order_id: u64,
    /// Maximum makers to match against (1..=64).
    pub max_fills: u16,
}

/// Accounts touched by matching.
#[event_cpi]
#[derive(Accounts)]
pub struct PlaceOrder<'info> {
    pub owner: Signer<'info>,

    #[account(mut, has_one = bids, has_one = asks, has_one = event_queue)]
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

    #[account(mut)]
    pub event_queue: AccountLoader<'info, EventQueueAccount>,
}

/// Unix time from the clock, rejecting negative values.
pub(crate) fn now() -> Result<u64> {
    u64::try_from(Clock::get()?.unix_timestamp).map_err(|_| error!(ClobError::InvalidTimestamp))
}

pub fn handle_place_order<'info>(
    ctx: Context<'info, PlaceOrder<'info>>,
    args: PlaceOrderArgs,
) -> Result<()> {
    let accs = &mut *ctx.accounts;
    let market_key = accs.market.key();
    let oo_key = accs.open_orders.key();
    let params = accs.market.params();
    let side = Side::from(args.side);
    let order = NewOrder {
        side,
        limit_price: PriceTicks::new(args.limit_price).anchor()?,
        max_base_lots: BaseLots(args.max_base_lots),
        order_type: args.order_type.into(),
        self_trade: args.self_trade.into(),
        client_order_id: args.client_order_id,
        max_fills: args.max_fills,
    };
    let timestamp = now()?;

    let mut oo = accs.open_orders.load_mut()?;
    let mut bids = accs.bids.load_mut()?;
    let mut asks = accs.asks.load_mut()?;
    let mut eq = accs.event_queue.load_mut()?;

    let slot = oo.state.find_free_slot();
    let taker = TakerInfo {
        owner: oo_key.to_bytes(),
        free_balance: oo.state.free_for(side),
        has_free_slot: slot.is_some(),
        order_seq: accs.market.order_seq,
        timestamp,
    };
    let first_new_seq = eq.queue.seq_num();
    let outcome = match_order(
        &mut bids.tree,
        &mut asks.tree,
        &mut eq.queue,
        &params,
        &order,
        &taker,
    )
    .anchor()?;
    oo.state
        .apply_taker(&params, side, &outcome, slot)
        .anchor()?;

    let market = &mut accs.market;
    market.fees_accrued = market
        .fees_accrued
        .checked_add(outcome.taker_fee)
        .ok_or(ClobError::Overflow)?;
    market.order_seq = market.order_seq.checked_add(1).ok_or(ClobError::Overflow)?;

    // Everything this order did to the book, for the indexer: the queue
    // entries it produced, read back in order (`iter_since` is O(new)).
    let mut fills = Vec::with_capacity(usize::from(outcome.fills));
    let mut removed = Vec::new();
    for ev in eq.queue.iter_since(first_new_seq) {
        match ev.decode().anchor()? {
            Event::Fill(f) => fills.push(FillRecord {
                seq_num: f.seq_num,
                maker: Pubkey::new_from_array(f.maker),
                maker_order_id: f.maker_order_id.get(),
                maker_client_order_id: f.maker_client_order_id,
                price: f.price,
                quantity: f.quantity,
                maker_out: f.maker_out != 0,
            }),
            Event::Out(o) => removed.push(RemovedOrder {
                open_orders: Pubkey::new_from_array(o.owner),
                order_id: o.order_id.get(),
                client_order_id: o.client_order_id,
                side: o.side,
                base_lots: o.quantity,
                reason: if o.reason == ferrox_core::events::OutReason::Evicted as u8 {
                    cancel_reason::EVICTED
                } else {
                    cancel_reason::SELF_TRADE
                },
            }),
        }
    }
    drop((oo, bids, asks, eq));

    emit_indexed(
        &accs.event_authority,
        &OrderPlaced {
            market: market_key,
            open_orders: oo_key,
            owner: accs.owner.key(),
            side: side as u8,
            order_type: order.order_type as u8,
            limit_price: args.limit_price,
            max_base_lots: args.max_base_lots,
            client_order_id: args.client_order_id,
            base_lots_filled: outcome.base_lots_filled,
            quote_notional: outcome.quote_notional,
            taker_fee: outcome.taker_fee,
            posted_order_id: outcome.posted.map(|p| p.order_id.0),
            posted_base_lots: outcome.posted.map_or(0, |p| p.base_lots.get()),
            expired_base_lots: outcome.expired_lots,
            timestamp,
            fills,
            removed,
        },
    )?;
    Ok(())
}
