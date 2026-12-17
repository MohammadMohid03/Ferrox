//! Program errors.
//!
//! Engine errors from `ferrox-core` map one-to-one onto variants here, so
//! clients see the same precise reason whether they simulate off-chain or
//! submit on-chain.

use anchor_lang::prelude::*;
use ferrox_core::CoreError;

/// Every error the Ferrox program can return.
#[error_code]
pub enum ClobError {
    #[msg("Arithmetic overflow")]
    Overflow,
    #[msg("Price must be greater than zero")]
    InvalidPrice,
    #[msg("Quantity must be greater than zero")]
    InvalidQuantity,
    #[msg("Invalid market parameters (lot/tick size or fees)")]
    InvalidMarketParams,
    #[msg("max_fills must be between 1 and the program limit")]
    InvalidMatchLimit,
    #[msg("Invalid enum value in account data")]
    InvalidEnumValue,
    #[msg("Order book side is full and the order is not better than the worst resting order")]
    BookFull,
    #[msg("Event queue is full; crank consume_events first")]
    EventQueueFull,
    #[msg("Event queue is empty")]
    EventQueueEmpty,
    #[msg("Duplicate order id")]
    DuplicateOrderId,
    #[msg("Order not found on the book (filled, cancelled, or awaiting the crank)")]
    OrderNotFound,
    #[msg("Too many open orders for this account")]
    TooManyOpenOrders,
    #[msg("Insufficient free balance in the open-orders account")]
    InsufficientFunds,
    #[msg("Post-only order would cross the book")]
    PostOnlyWouldCross,
    #[msg("Fill-or-kill order could not be completely filled")]
    FillOrKillNotFilled,
    #[msg("Order would trade against the owner's own resting order")]
    SelfTrade,
    #[msg("Internal invariant violated")]
    InvariantViolation,
    #[msg("Base and quote mints must differ")]
    SameMint,
    #[msg("Bids, asks and event queue must be distinct accounts")]
    DuplicateBookAccount,
    #[msg("Account has the wrong size")]
    InvalidAccountSize,
    #[msg("Mint uses a Token-2022 extension that is not supported")]
    UnsupportedMintExtension,
    #[msg("Amount must be greater than zero")]
    ZeroAmount,
    #[msg("Open-orders account for the next event was not supplied")]
    MissingOpenOrdersAccount,
    #[msg("Open-orders account belongs to a different market")]
    WrongMarket,
    #[msg("Remaining account must be writable")]
    AccountNotWritable,
    #[msg("No fees to collect")]
    NoFeesToCollect,
    #[msg("Clock returned a negative timestamp")]
    InvalidTimestamp,
}

impl From<CoreError> for ClobError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::Overflow => Self::Overflow,
            CoreError::InvalidPrice => Self::InvalidPrice,
            CoreError::InvalidQuantity => Self::InvalidQuantity,
            CoreError::InvalidMarketParams => Self::InvalidMarketParams,
            CoreError::InvalidMatchLimit => Self::InvalidMatchLimit,
            CoreError::InvalidEnumValue => Self::InvalidEnumValue,
            CoreError::BookFull => Self::BookFull,
            CoreError::EventQueueFull => Self::EventQueueFull,
            CoreError::EventQueueEmpty => Self::EventQueueEmpty,
            CoreError::DuplicateOrderId => Self::DuplicateOrderId,
            CoreError::OrderNotFound => Self::OrderNotFound,
            CoreError::TooManyOpenOrders => Self::TooManyOpenOrders,
            CoreError::InsufficientFunds => Self::InsufficientFunds,
            CoreError::PostOnlyWouldCross => Self::PostOnlyWouldCross,
            CoreError::FillOrKillNotFilled => Self::FillOrKillNotFilled,
            CoreError::SelfTrade => Self::SelfTrade,
            CoreError::InvariantViolation => Self::InvariantViolation,
        }
    }
}

/// Extension to turn engine results into Anchor results with `?`.
pub trait IntoAnchor<T> {
    /// Maps the engine error to its program error.
    fn anchor(self) -> Result<T>;
}

impl<T> IntoAnchor<T> for core::result::Result<T, CoreError> {
    fn anchor(self) -> Result<T> {
        self.map_err(|e| error!(ClobError::from(e)))
    }
}
