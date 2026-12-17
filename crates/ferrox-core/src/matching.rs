//! The matching engine.
//!
//! [`match_order`] runs in two passes:
//!
//! 1. **Plan** walks the opposite side best-first *without mutating anything*
//!    and decides every outcome: fills, self-trade handling, whether the
//!    remainder posts, eviction, events needed and the exact cost to the
//!    taker. Every error (post-only cross, fill-or-kill shortfall, self-trade
//!    abort, insufficient funds, full queue or book) is raised here.
//! 2. **Execute** replays the plan. Because the plan only visited leaves in
//!    best-first order, and execution removes or shrinks exactly those leaves
//!    in the same order, "the current best leaf" at each step is the leaf the
//!    plan saw.
//!
//! Hence the engine is atomic: on `Err` nothing has changed, which keeps the
//! off-chain users of this crate (simulators, the bot) as safe as the
//! program, where the runtime would revert anyway.

use crate::critbit::{CritbitTree, LeafNode};
use crate::error::{CoreError, CoreResult};
use crate::events::{EventQueue, FillEvent, OutEvent, OutReason};
use crate::params::MarketParams;
use crate::units::{BaseLots, OrderId, PriceTicks, Side};

/// Upper bound on `max_fills`, keeping one `place_order` within the compute
/// budget even when every step crosses a different maker.
pub const MAX_FILLS_LIMIT: u16 = 64;

/// How an order interacts with the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum OrderType {
    /// Match what crosses, post the rest.
    Limit = 0,
    /// Rejected if any part would match; otherwise posted.
    PostOnly = 1,
    /// Match what crosses, drop the rest.
    ImmediateOrCancel = 2,
    /// Match the full quantity or fail.
    FillOrKill = 3,
}

impl OrderType {
    /// Decodes a raw discriminant.
    pub const fn try_from_u8(v: u8) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::Limit),
            1 => Ok(Self::PostOnly),
            2 => Ok(Self::ImmediateOrCancel),
            3 => Ok(Self::FillOrKill),
            _ => Err(CoreError::InvalidEnumValue),
        }
    }

    const fn can_post(self) -> bool {
        matches!(self, Self::Limit | Self::PostOnly)
    }
}

/// What happens when a taker would match its own resting order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SelfTradeBehavior {
    /// Cancel the resting order (via an out event) and keep matching.
    CancelResting = 0,
    /// Stop matching; the taker's remainder is dropped, never posted.
    CancelTaking = 1,
    /// Fail the whole instruction.
    AbortTransaction = 2,
}

impl SelfTradeBehavior {
    /// Decodes a raw discriminant.
    pub const fn try_from_u8(v: u8) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::CancelResting),
            1 => Ok(Self::CancelTaking),
            2 => Ok(Self::AbortTransaction),
            _ => Err(CoreError::InvalidEnumValue),
        }
    }
}

/// An incoming order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewOrder {
    /// Buy or sell.
    pub side: Side,
    /// Worst acceptable price; also the price of any posted remainder.
    pub limit_price: PriceTicks,
    /// Quantity in base lots; must be non-zero.
    pub max_base_lots: BaseLots,
    /// Matching behaviour.
    pub order_type: OrderType,
    /// Self-trade prevention mode.
    pub self_trade: SelfTradeBehavior,
    /// Client id echoed in events and stored with a posted order.
    pub client_order_id: u64,
    /// Maximum makers to visit (fills plus self-trade cancels), in
    /// `1..=MAX_FILLS_LIMIT`.
    pub max_fills: u16,
}

impl NewOrder {
    /// Checks quantity and match limit.
    pub const fn validate(&self) -> CoreResult<()> {
        if self.max_base_lots.get() == 0 {
            return Err(CoreError::InvalidQuantity);
        }
        if self.max_fills == 0 || self.max_fills > MAX_FILLS_LIMIT {
            return Err(CoreError::InvalidMatchLimit);
        }
        Ok(())
    }
}

/// Facts about the taker the engine needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakerInfo {
    /// Taker open-orders account address.
    pub owner: [u8; 32],
    /// Free balance of the paying asset (quote for bids, base for asks).
    pub free_balance: u64,
    /// Whether the taker has a free order slot for a posted remainder.
    pub has_free_slot: bool,
    /// Unique per-market sequence number for a posted order's id.
    pub order_seq: u64,
    /// Unix timestamp.
    pub timestamp: u64,
}

/// A remainder that was posted to the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostedOrder {
    /// New order id.
    pub order_id: OrderId,
    /// Posted quantity.
    pub base_lots: BaseLots,
    /// Funds locked for it (quote for bids, base for asks).
    pub lock: u64,
    /// Client id.
    pub client_order_id: u64,
}

/// An order evicted to make room for a better one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvictedOrder {
    /// Evicted order id.
    pub order_id: OrderId,
    /// Its owner's open-orders account.
    pub owner: [u8; 32],
    /// Quantity released.
    pub base_lots: BaseLots,
}

/// Result of a successful match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MatchOutcome {
    /// Base lots bought or sold.
    pub base_lots_filled: u64,
    /// Gross quote notional of the fills.
    pub quote_notional: u64,
    /// Taker fee, in quote atoms.
    pub taker_fee: u64,
    /// Total debited from the taker's paying asset (fills, fee and the lock
    /// of any posted remainder).
    pub taker_cost: u64,
    /// Number of fill events.
    pub fills: u16,
    /// Number of own resting orders cancelled by self-trade prevention.
    pub self_trade_cancels: u16,
    /// Lots neither filled nor posted.
    pub expired_lots: u64,
    /// Posted remainder, if any.
    pub posted: Option<PostedOrder>,
    /// Order evicted to make room, if any.
    pub evicted: Option<EvictedOrder>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Filled,
    NoCross,
    Exhausted,
    MatchLimit,
    SelfTradeTaking,
}

fn leaf_price(leaf: &LeafNode) -> u64 {
    OrderId(leaf.key_u128()).price_ticks()
}

/// Handle of the best order on a side: highest bid or lowest ask.
#[must_use]
pub fn best_handle(tree: &CritbitTree, side: Side) -> Option<u32> {
    match side {
        Side::Bid => tree.max_leaf(),
        Side::Ask => tree.min_leaf(),
    }
}

/// Best price on a side.
#[must_use]
pub fn best_price(tree: &CritbitTree, side: Side) -> Option<u64> {
    best_handle(tree, side)
        .and_then(|h| tree.leaf(h))
        .map(leaf_price)
}

fn worst_handle(tree: &CritbitTree, side: Side) -> Option<u32> {
    best_handle(tree, side.opposite())
}

/// Everything [`match_order`]'s execute pass needs, decided read-only.
struct Plan {
    /// Makers to visit (fills plus self-trade cancels).
    steps: u16,
    fills: u16,
    self_trade_cancels: u16,
    filled: u64,
    notional: u64,
    remaining: u64,
    post: bool,
    evict: Option<u32>,
    taker_fee: u64,
    posted_lock: u64,
    taker_cost: u64,
}

fn crosses(side: Side, maker_price: u64, limit: u64) -> bool {
    match side {
        Side::Bid => maker_price <= limit,
        Side::Ask => maker_price >= limit,
    }
}

/// On a full side, the order to evict for a new order at `limit`: the worst
/// resting order, and only if the new price is strictly better. `Ok(None)`
/// when the side has room.
fn eviction(own: &CritbitTree, side: Side, limit: u64) -> CoreResult<Option<u32>> {
    if !own.is_full() {
        return Ok(None);
    }
    let worst = worst_handle(own, side).ok_or(CoreError::InvariantViolation)?;
    let worst_price = own
        .leaf(worst)
        .map(leaf_price)
        .ok_or(CoreError::InvariantViolation)?;
    let strictly_better = match side {
        Side::Bid => limit > worst_price,
        Side::Ask => limit < worst_price,
    };
    if strictly_better {
        Ok(Some(worst))
    } else {
        Err(CoreError::BookFull)
    }
}

/// Read-only pass: decides every outcome and raises every error.
fn plan(
    opposite: &CritbitTree,
    own: &CritbitTree,
    queue: &EventQueue,
    params: &MarketParams,
    order: &NewOrder,
    taker: &TakerInfo,
) -> CoreResult<Plan> {
    order.validate()?;
    let side = order.side;
    let limit = order.limit_price.get();
    let mut remaining = order.max_base_lots.get();
    let (mut steps, mut fills, mut self_trade_cancels) = (0u16, 0u16, 0u16);
    let (mut filled, mut notional) = (0u64, 0u64);
    let mut stop = Stop::Exhausted;
    for (_, leaf) in opposite.iter(side == Side::Bid) {
        if remaining == 0 {
            stop = Stop::Filled;
            break;
        }
        let price = leaf_price(leaf);
        if !crosses(side, price, limit) {
            stop = Stop::NoCross;
            break;
        }
        if order.order_type == OrderType::PostOnly {
            return Err(CoreError::PostOnlyWouldCross);
        }
        if steps >= order.max_fills {
            stop = Stop::MatchLimit;
            break;
        }
        if leaf.owner == taker.owner {
            match order.self_trade {
                SelfTradeBehavior::AbortTransaction => return Err(CoreError::SelfTrade),
                SelfTradeBehavior::CancelTaking => {
                    stop = Stop::SelfTradeTaking;
                    break;
                }
                SelfTradeBehavior::CancelResting => {
                    steps += 1;
                    self_trade_cancels += 1;
                    continue;
                }
            }
        }
        let take = remaining.min(leaf.quantity);
        let fill_notional = params.quote_notional(PriceTicks::new(price)?, BaseLots(take))?;
        notional = notional
            .checked_add(fill_notional)
            .ok_or(CoreError::Overflow)?;
        filled += take;
        remaining -= take;
        steps += 1;
        fills += 1;
    }
    if remaining == 0 {
        stop = Stop::Filled;
    }
    if order.order_type == OrderType::FillOrKill && remaining > 0 {
        return Err(CoreError::FillOrKillNotFilled);
    }

    // Posting while the book still crosses (match limit hit, or own order in
    // the way with CancelTaking) would leave a crossed book, so the
    // remainder expires in those cases.
    let post = order.order_type.can_post()
        && remaining > 0
        && matches!(stop, Stop::NoCross | Stop::Exhausted);
    let mut events = usize::from(steps);
    let mut evict = None;
    if post {
        if !taker.has_free_slot {
            return Err(CoreError::TooManyOpenOrders);
        }
        evict = eviction(own, side, limit)?;
        events += usize::from(evict.is_some());
    }
    if events > queue.free_capacity() {
        return Err(CoreError::EventQueueFull);
    }

    let taker_fee = params.taker_fee(notional)?;
    let posted_lock = if post {
        params.order_lock(side, order.limit_price, BaseLots(remaining))?
    } else {
        0
    };
    let spent = match side {
        Side::Bid => notional.checked_add(taker_fee).ok_or(CoreError::Overflow)?,
        Side::Ask => params.base_atoms(BaseLots(filled))?,
    };
    let taker_cost = spent.checked_add(posted_lock).ok_or(CoreError::Overflow)?;
    if taker_cost > taker.free_balance {
        return Err(CoreError::InsufficientFunds);
    }
    Ok(Plan {
        steps,
        fills,
        self_trade_cancels,
        filled,
        notional,
        remaining,
        post,
        evict,
        taker_fee,
        posted_lock,
        taker_cost,
    })
}

/// Write pass: replays `plan`. The plan visited makers best-first, and this
/// removes or shrinks exactly those makers in the same order, so the current
/// best maker at each step is the one the plan saw.
fn execute(
    opposite: &mut CritbitTree,
    own: &mut CritbitTree,
    queue: &mut EventQueue,
    order: &NewOrder,
    taker: &TakerInfo,
    plan: &Plan,
) -> CoreResult<(Option<PostedOrder>, Option<EvictedOrder>)> {
    let side = order.side;
    let maker_side = side.opposite();
    let mut left = order.max_base_lots.get();
    for _ in 0..plan.steps {
        let handle = best_handle(opposite, maker_side).ok_or(CoreError::InvariantViolation)?;
        let leaf = *opposite.leaf(handle).ok_or(CoreError::InvariantViolation)?;
        let key = leaf.key_u128();
        if leaf.owner == taker.owner {
            opposite.remove(key).ok_or(CoreError::InvariantViolation)?;
            queue.push(OutEvent::new(
                maker_side,
                OutReason::SelfTrade,
                taker.timestamp,
                leaf.owner,
                key,
                leaf.client_order_id,
                leaf.quantity,
            ))?;
            continue;
        }
        let take = left.min(leaf.quantity);
        let maker_out = take == leaf.quantity;
        queue.push(FillEvent::new(
            side,
            maker_out,
            taker.timestamp,
            leaf.owner,
            taker.owner,
            key,
            leaf.client_order_id,
            order.client_order_id,
            leaf_price(&leaf),
            take,
            leaf.quantity,
        ))?;
        if maker_out {
            opposite.remove(key).ok_or(CoreError::InvariantViolation)?;
        } else {
            let resting = opposite
                .leaf_mut(handle)
                .ok_or(CoreError::InvariantViolation)?;
            resting.quantity -= take;
        }
        left -= take;
    }
    debug_assert_eq!(left, plan.remaining);

    let mut evicted = None;
    if let Some(handle) = plan.evict {
        let leaf = *own.leaf(handle).ok_or(CoreError::InvariantViolation)?;
        own.remove(leaf.key_u128())
            .ok_or(CoreError::InvariantViolation)?;
        queue.push(OutEvent::new(
            side,
            OutReason::Evicted,
            taker.timestamp,
            leaf.owner,
            leaf.key_u128(),
            leaf.client_order_id,
            leaf.quantity,
        ))?;
        evicted = Some(EvictedOrder {
            order_id: OrderId(leaf.key_u128()),
            owner: leaf.owner,
            base_lots: BaseLots(leaf.quantity),
        });
    }

    let posted = if plan.post {
        let order_id = OrderId::new(side, order.limit_price, taker.order_seq);
        own.insert(LeafNode::new(
            order_id.0,
            taker.owner,
            plan.remaining,
            order.client_order_id,
            taker.timestamp,
        ))?;
        Some(PostedOrder {
            order_id,
            base_lots: BaseLots(plan.remaining),
            lock: plan.posted_lock,
            client_order_id: order.client_order_id,
        })
    } else {
        None
    };
    Ok((posted, evicted))
}

/// Matches `order` against the book and posts any eligible remainder.
///
/// `bids`/`asks` are the two book sides; fills and outs are pushed to
/// `queue`. The caller settles the taker with
/// [`crate::open_orders::OpenOrdersState::apply_taker`].
///
/// # Errors
/// Any [`CoreError`] from validation; the book and queue are unchanged.
pub fn match_order(
    bids: &mut CritbitTree,
    asks: &mut CritbitTree,
    queue: &mut EventQueue,
    params: &MarketParams,
    order: &NewOrder,
    taker: &TakerInfo,
) -> CoreResult<MatchOutcome> {
    let (opposite, own) = match order.side {
        Side::Bid => (asks, bids),
        Side::Ask => (bids, asks),
    };
    let plan = plan(opposite, own, queue, params, order, taker)?;
    let (posted, evicted) = execute(opposite, own, queue, order, taker, &plan)?;
    Ok(MatchOutcome {
        base_lots_filled: plan.filled,
        quote_notional: plan.notional,
        taker_fee: plan.taker_fee,
        taker_cost: plan.taker_cost,
        fills: plan.fills,
        self_trade_cancels: plan.self_trade_cancels,
        expired_lots: if plan.post { 0 } else { plan.remaining },
        posted,
        evicted,
    })
}

/// Removes a resting order owned by `owner`.
///
/// # Errors
/// [`CoreError::OrderNotFound`] if the id is not on this side or belongs to
/// someone else (the tree is unchanged in both cases).
pub fn cancel_order(
    tree: &mut CritbitTree,
    order_id: OrderId,
    owner: &[u8; 32],
) -> CoreResult<LeafNode> {
    let handle = tree.find(order_id.0).ok_or(CoreError::OrderNotFound)?;
    let leaf = tree.leaf(handle).ok_or(CoreError::InvariantViolation)?;
    if &leaf.owner != owner {
        return Err(CoreError::OrderNotFound);
    }
    tree.remove(order_id.0).ok_or(CoreError::InvariantViolation)
}
