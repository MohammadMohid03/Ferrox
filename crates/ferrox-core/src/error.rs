//! Errors produced by the order book engine.
//!
//! The on-chain program maps every variant one-to-one onto its Anchor error
//! enum, so the messages here are what end users ultimately see.

use thiserror::Error;

/// Every way an engine operation can fail.
///
/// Engine operations are *atomic*: when one of these is returned, no book,
/// queue or balance state has been modified.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    /// An intermediate or final amount does not fit its integer type.
    #[error("arithmetic overflow")]
    Overflow,
    /// Prices must be at least one tick.
    #[error("price must be greater than zero")]
    InvalidPrice,
    /// Quantities must be at least one lot.
    #[error("quantity must be greater than zero")]
    InvalidQuantity,
    /// Market parameters are out of range (zero lot/tick size, bad fees).
    #[error("invalid market parameters")]
    InvalidMarketParams,
    /// `max_fills` is zero or above [`crate::matching::MAX_FILLS_LIMIT`].
    #[error("invalid match limit")]
    InvalidMatchLimit,
    /// A raw discriminant did not decode to a known enum value.
    #[error("invalid enum value")]
    InvalidEnumValue,
    /// The order book side holds the maximum number of orders and the new
    /// order is not better than the worst resting one.
    #[error("order book side is full")]
    BookFull,
    /// The event queue cannot hold the events this operation would produce.
    #[error("event queue is full; crank consume_events")]
    EventQueueFull,
    /// The event queue has no events to pop.
    #[error("event queue is empty")]
    EventQueueEmpty,
    /// An order id is already present in the book.
    #[error("duplicate order id")]
    DuplicateOrderId,
    /// The order is not resting on the book (already filled, cancelled or
    /// awaiting the crank).
    #[error("order not found")]
    OrderNotFound,
    /// The owner's open-orders account has no free order slot.
    #[error("too many open orders")]
    TooManyOpenOrders,
    /// The free balance is smaller than the amount required.
    #[error("insufficient free balance")]
    InsufficientFunds,
    /// A post-only order would have matched immediately.
    #[error("post-only order would cross the book")]
    PostOnlyWouldCross,
    /// A fill-or-kill order could not be filled in full.
    #[error("fill-or-kill order could not be completely filled")]
    FillOrKillNotFilled,
    /// The order would match against the taker's own resting order and the
    /// chosen self-trade behaviour is to abort.
    #[error("order would trade against the owner's own order")]
    SelfTrade,
    /// Persistent state violates an engine invariant. Never expected; it
    /// signals a bug or corrupted account data.
    #[error("internal invariant violated")]
    InvariantViolation,
}

/// Convenience alias used throughout the crate.
pub type CoreResult<T> = Result<T, CoreError>;
