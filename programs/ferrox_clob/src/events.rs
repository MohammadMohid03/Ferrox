//! Anchor events consumed by the off-chain indexer.
//!
//! # Two delivery channels
//!
//! **Indexed events** ([`MarketInitialized`], [`OrderPlaced`],
//! [`OrdersCancelled`]) are delivered with a self-CPI (Anchor's "event CPI"):
//! the event bytes travel as the data of an inner instruction the program
//! sends to itself, signed by the `__event_authority` PDA. RPC nodes record
//! inner instructions in full, whereas program logs are cut off after
//! 10 KB per transaction. A 64-fill sweep would overflow the logs, so an
//! indexer reading logs could silently miss trades.
//!
//! To keep the CPI overhead to one call per instruction, events are batched:
//! an order's fills and the resting orders it removed travel inside its
//! single [`OrderPlaced`], and `cancel_all` emits one [`OrdersCancelled`].
//!
//! **Informational events** ([`FundsMoved`], [`EventsConsumed`],
//! [`FeesCollected`]) are ordinary `emit!` logs. Nothing off-chain depends on
//! them for correctness.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::program::invoke_signed;

/// Seed of the event-authority PDA (fixed by Anchor's `#[event_cpi]`).
pub const EVENT_AUTHORITY_SEED: &[u8] = b"__event_authority";

/// Exact borsh-encoded size of an indexed event, so it can be serialized
/// into one buffer allocated up front.
///
/// The SBF heap is a 32 KiB bump allocator that never frees, so a buffer
/// that grows by doubling (as `Event::data` does) costs about twice its final
/// size. That overflowed the heap on a 64-fill `OrderPlaced`.
/// `encoded_len_matches_borsh` checks these sizes against the real encoding.
pub trait EncodedLen {
    /// Bytes `AnchorSerialize::serialize` writes for `self`.
    fn encoded_len(&self) -> usize;
}

const PUBKEY_LEN: usize = 32;
const VEC_PREFIX_LEN: usize = 4;
/// `seq_num, maker, maker_order_id, maker_client_order_id, price, quantity, maker_out`.
const FILL_RECORD_LEN: usize = 8 + PUBKEY_LEN + 16 + 8 + 8 + 8 + 1;
/// `open_orders, order_id, client_order_id, side, base_lots, reason`.
const REMOVED_ORDER_LEN: usize = PUBKEY_LEN + 16 + 8 + 1 + 8 + 1;

impl EncodedLen for MarketInitialized {
    fn encoded_len(&self) -> usize {
        7 * PUBKEY_LEN + 1 + 1 + 8 + 8 + 2 + 2 + 8
    }
}

impl EncodedLen for OrderPlaced {
    fn encoded_len(&self) -> usize {
        let posted_id = if self.posted_order_id.is_some() {
            1 + 16
        } else {
            1
        };
        3 * PUBKEY_LEN                      // market, open_orders, owner
            + 1 + 1                         // side, order_type
            + 6 * 8                         // limit_price .. taker_fee
            + posted_id
            + 3 * 8                         // posted, expired, timestamp
            + VEC_PREFIX_LEN + self.fills.len() * FILL_RECORD_LEN
            + VEC_PREFIX_LEN + self.removed.len() * REMOVED_ORDER_LEN
    }
}

impl EncodedLen for OrdersCancelled {
    fn encoded_len(&self) -> usize {
        PUBKEY_LEN + 8 + VEC_PREFIX_LEN + self.orders.len() * REMOVED_ORDER_LEN
    }
}

/// Emits `event` through a self-CPI signed by the event authority.
///
/// Equivalent to Anchor's `emit_cpi!`, but:
/// - it takes the authority account directly, so handlers can call it while
///   holding borrows of `ctx.accounts`;
/// - it writes the instruction data into a single exactly-sized buffer and
///   moves it into the instruction, so nothing is copied.
pub fn emit_indexed<E>(event_authority: &AccountInfo, event: &E) -> Result<()>
where
    E: anchor_lang::Event + EncodedLen,
{
    let tag = anchor_lang::event::EVENT_IX_TAG_LE;
    let mut data = Vec::with_capacity(tag.len() + E::DISCRIMINATOR.len() + event.encoded_len());
    data.extend_from_slice(tag);
    data.extend_from_slice(E::DISCRIMINATOR);
    event.serialize(&mut data)?;
    let ix = Instruction {
        program_id: crate::ID,
        accounts: vec![AccountMeta::new_readonly(*event_authority.key, true)],
        data,
    };
    invoke_signed(
        &ix,
        core::slice::from_ref(event_authority),
        &[&[EVENT_AUTHORITY_SEED, &[crate::EVENT_AUTHORITY_AND_BUMP.1]]],
    )
    .map_err(Into::into)
}

/// A market was created. (Indexed.)
#[event]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketInitialized {
    /// Market address.
    pub market: Pubkey,
    /// Market authority (fee collector).
    pub authority: Pubkey,
    /// Base mint.
    pub base_mint: Pubkey,
    /// Quote mint.
    pub quote_mint: Pubkey,
    /// Bids book side.
    pub bids: Pubkey,
    /// Asks book side.
    pub asks: Pubkey,
    /// Event queue.
    pub event_queue: Pubkey,
    /// Base mint decimals.
    pub base_decimals: u8,
    /// Quote mint decimals.
    pub quote_decimals: u8,
    /// Base atoms per lot.
    pub base_lot_size: u64,
    /// Quote atoms per lot per tick.
    pub quote_tick_size: u64,
    /// Taker fee (bps).
    pub taker_fee_bps: u16,
    /// Maker fee (bps).
    pub maker_fee_bps: u16,
    /// Unix timestamp.
    pub timestamp: u64,
}

/// One fill of an incoming order against a resting maker order.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillRecord {
    /// Event-queue sequence number; `(market, seq_num)` identifies the fill.
    pub seq_num: u64,
    /// Maker open-orders account.
    pub maker: Pubkey,
    /// Maker order id.
    pub maker_order_id: u128,
    /// Maker client order id.
    pub maker_client_order_id: u64,
    /// Execution price (ticks): always the maker's price.
    pub price: u64,
    /// Lots filled.
    pub quantity: u64,
    /// Whether the maker order is now fully filled.
    pub maker_out: bool,
}

/// A resting order that left the book without trading.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemovedOrder {
    /// Owner open-orders account.
    pub open_orders: Pubkey,
    /// Order id.
    pub order_id: u128,
    /// Client order id.
    pub client_order_id: u64,
    /// 0 = bid, 1 = ask.
    pub side: u8,
    /// Lots that were still resting.
    pub base_lots: u64,
    /// See [`cancel_reason`].
    pub reason: u8,
}

/// Reason codes for [`RemovedOrder::reason`].
pub mod cancel_reason {
    /// Cancelled by its owner.
    pub const OWNER: u8 = 0;
    /// Removed by self-trade prevention.
    pub const SELF_TRADE: u8 = 1;
    /// Evicted by a better order on a full book side.
    pub const EVICTED: u8 = 2;
}

/// An order was placed, with everything it did to the book. (Indexed.)
#[event]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderPlaced {
    /// Market address.
    pub market: Pubkey,
    /// Taker open-orders account.
    pub open_orders: Pubkey,
    /// Wallet that signed.
    pub owner: Pubkey,
    /// 0 = bid, 1 = ask.
    pub side: u8,
    /// 0 limit, 1 post-only, 2 IOC, 3 FOK.
    pub order_type: u8,
    /// Limit price (ticks).
    pub limit_price: u64,
    /// Requested quantity (lots).
    pub max_base_lots: u64,
    /// Client order id.
    pub client_order_id: u64,
    /// Lots filled immediately.
    pub base_lots_filled: u64,
    /// Quote notional of those fills.
    pub quote_notional: u64,
    /// Taker fee paid.
    pub taker_fee: u64,
    /// Id of the posted remainder, if any.
    pub posted_order_id: Option<u128>,
    /// Lots posted.
    pub posted_base_lots: u64,
    /// Lots that neither filled nor posted.
    pub expired_base_lots: u64,
    /// Unix timestamp.
    pub timestamp: u64,
    /// Fills, in execution order.
    pub fills: Vec<FillRecord>,
    /// Resting orders removed by self-trade prevention or eviction.
    pub removed: Vec<RemovedOrder>,
}

/// Resting orders were cancelled by their owner. (Indexed.)
#[event]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrdersCancelled {
    /// Market address.
    pub market: Pubkey,
    /// Unix timestamp.
    pub timestamp: u64,
    /// The cancelled orders (reason [`cancel_reason::OWNER`]).
    pub orders: Vec<RemovedOrder>,
}

/// Tokens moved between a user and the vaults. (Informational.)
#[event]
pub struct FundsMoved {
    /// Market address.
    pub market: Pubkey,
    /// Open-orders account.
    pub open_orders: Pubkey,
    /// 0 deposit, 1 withdraw, 2 settle.
    pub kind: u8,
    /// Base atoms.
    pub base_amount: u64,
    /// Quote atoms.
    pub quote_amount: u64,
}

/// The crank processed events. (Informational.)
#[event]
pub struct EventsConsumed {
    /// Market address.
    pub market: Pubkey,
    /// Events processed.
    pub count: u16,
    /// Events still queued.
    pub remaining: u32,
}

/// Fees were collected. (Informational.)
#[event]
pub struct FeesCollected {
    /// Market address.
    pub market: Pubkey,
    /// Quote atoms collected.
    pub amount: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn borsh_len<T: AnchorSerialize>(v: &T) -> usize {
        let mut buf = Vec::new();
        v.serialize(&mut buf).unwrap();
        buf.len()
    }

    fn fill() -> FillRecord {
        FillRecord {
            seq_num: 1,
            maker: Pubkey::new_unique(),
            maker_order_id: u128::MAX,
            maker_client_order_id: 2,
            price: 3,
            quantity: 4,
            maker_out: true,
        }
    }

    fn removed() -> RemovedOrder {
        RemovedOrder {
            open_orders: Pubkey::new_unique(),
            order_id: 5,
            client_order_id: 6,
            side: 1,
            base_lots: 7,
            reason: cancel_reason::EVICTED,
        }
    }

    #[test]
    fn encoded_len_matches_borsh() {
        let market = MarketInitialized {
            market: Pubkey::new_unique(),
            authority: Pubkey::new_unique(),
            base_mint: Pubkey::new_unique(),
            quote_mint: Pubkey::new_unique(),
            bids: Pubkey::new_unique(),
            asks: Pubkey::new_unique(),
            event_queue: Pubkey::new_unique(),
            base_decimals: 9,
            quote_decimals: 6,
            base_lot_size: 1,
            quote_tick_size: 1,
            taker_fee_bps: 20,
            maker_fee_bps: 5,
            timestamp: 1,
        };
        assert_eq!(market.encoded_len(), borsh_len(&market));

        for (posted, fills, removes) in [
            (None, 0, 0),
            (Some(9u128 << 64), 1, 0),
            (None, 64, 2),
            (Some(1), 3, 1),
        ] {
            let placed = OrderPlaced {
                market: Pubkey::new_unique(),
                open_orders: Pubkey::new_unique(),
                owner: Pubkey::new_unique(),
                side: 0,
                order_type: 2,
                limit_price: 1,
                max_base_lots: 2,
                client_order_id: 3,
                base_lots_filled: 4,
                quote_notional: 5,
                taker_fee: 6,
                posted_order_id: posted,
                posted_base_lots: 7,
                expired_base_lots: 8,
                timestamp: 9,
                fills: vec![fill(); fills],
                removed: vec![removed(); removes],
            };
            assert_eq!(placed.encoded_len(), borsh_len(&placed));
        }

        for n in [0, 1, 32] {
            let cancelled = OrdersCancelled {
                market: Pubkey::new_unique(),
                timestamp: 1,
                orders: vec![removed(); n],
            };
            assert_eq!(cancelled.encoded_len(), borsh_len(&cancelled));
        }
    }
}
