//! Fixed-capacity ring buffer of fill and out events.
//!
//! Matching only has the taker's open-orders account available, so maker-side
//! effects are recorded here and applied later by the permissionless
//! `consume_events` crank. Off-chain consumers (indexer, bots) read the same
//! queue.

use bytemuck::{cast_ref, Pod, Zeroable};

use crate::error::{CoreError, CoreResult};
use crate::units::{PodU128, Side};

/// Events the queue can hold.
pub const EVENT_QUEUE_CAPACITY: usize = 256;

/// Discriminant for [`FillEvent`].
pub const EVENT_KIND_FILL: u8 = 1;
/// Discriminant for [`OutEvent`].
pub const EVENT_KIND_OUT: u8 = 2;

/// Why an order left the book without being filled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum OutReason {
    /// Removed by self-trade prevention (`CancelResting`).
    SelfTrade = 0,
    /// Evicted by a better-priced order while the side was full.
    Evicted = 1,
}

impl OutReason {
    /// Decodes a raw discriminant.
    pub const fn try_from_u8(v: u8) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::SelfTrade),
            1 => Ok(Self::Evicted),
            _ => Err(CoreError::InvalidEnumValue),
        }
    }
}

/// Untyped 144-byte event slot. Every event type stores `seq_num` at byte
/// offset 8, which the queue stamps on push.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct AnyEvent {
    /// [`EVENT_KIND_FILL`] or [`EVENT_KIND_OUT`].
    pub kind: u8,
    _pad: [u8; 7],
    data: [u64; 17],
}

/// A maker order was (partially) filled by a taker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FillEvent {
    /// Always [`EVENT_KIND_FILL`].
    pub kind: u8,
    /// [`Side`] of the taker, as `u8`.
    pub taker_side: u8,
    /// 1 if the maker order is now fully filled and left the book.
    pub maker_out: u8,
    _pad: [u8; 5],
    /// Queue-wide sequence number.
    pub seq_num: u64,
    /// Unix timestamp of the match.
    pub timestamp: u64,
    /// Maker open-orders account.
    pub maker: [u8; 32],
    /// Taker open-orders account.
    pub taker: [u8; 32],
    /// Maker order id.
    pub maker_order_id: PodU128,
    /// Maker client order id.
    pub maker_client_order_id: u64,
    /// Taker client order id.
    pub taker_client_order_id: u64,
    /// Execution price (the maker's price), in ticks.
    pub price: u64,
    /// Filled quantity in base lots.
    pub quantity: u64,
    /// Maker order quantity before this fill, needed for exact fee release.
    pub maker_qty_before: u64,
}

/// An order left the book without being filled (self-trade or eviction).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct OutEvent {
    /// Always [`EVENT_KIND_OUT`].
    pub kind: u8,
    /// [`Side`] of the removed order.
    pub side: u8,
    /// [`OutReason`] as `u8`.
    pub reason: u8,
    _pad: [u8; 5],
    /// Queue-wide sequence number.
    pub seq_num: u64,
    /// Unix timestamp.
    pub timestamp: u64,
    /// Owner open-orders account.
    pub owner: [u8; 32],
    /// Removed order id.
    pub order_id: PodU128,
    /// Client order id of the removed order.
    pub client_order_id: u64,
    /// Remaining quantity released, in base lots.
    pub quantity: u64,
    _reserved: [u64; 7],
}

const _: () = assert!(core::mem::size_of::<AnyEvent>() == 144);
const _: () = assert!(core::mem::size_of::<FillEvent>() == 144);
const _: () = assert!(core::mem::size_of::<OutEvent>() == 144);

impl FillEvent {
    /// Builds a fill event; `seq_num` is assigned by the queue.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        taker_side: Side,
        maker_out: bool,
        timestamp: u64,
        maker: [u8; 32],
        taker: [u8; 32],
        maker_order_id: u128,
        maker_client_order_id: u64,
        taker_client_order_id: u64,
        price: u64,
        quantity: u64,
        maker_qty_before: u64,
    ) -> Self {
        Self {
            kind: EVENT_KIND_FILL,
            taker_side: taker_side as u8,
            maker_out: u8::from(maker_out),
            _pad: [0; 5],
            seq_num: 0,
            timestamp,
            maker,
            taker,
            maker_order_id: maker_order_id.into(),
            maker_client_order_id,
            taker_client_order_id,
            price,
            quantity,
            maker_qty_before,
        }
    }

    /// The taker's side.
    pub fn taker_side(&self) -> CoreResult<Side> {
        Side::try_from_u8(self.taker_side)
    }
}

impl OutEvent {
    /// Builds an out event; `seq_num` is assigned by the queue.
    #[must_use]
    pub fn new(
        side: Side,
        reason: OutReason,
        timestamp: u64,
        owner: [u8; 32],
        order_id: u128,
        client_order_id: u64,
        quantity: u64,
    ) -> Self {
        Self {
            kind: EVENT_KIND_OUT,
            side: side as u8,
            reason: reason as u8,
            _pad: [0; 5],
            seq_num: 0,
            timestamp,
            owner,
            order_id: order_id.into(),
            client_order_id,
            quantity,
            _reserved: [0; 7],
        }
    }

    /// The removed order's side.
    pub fn side(&self) -> CoreResult<Side> {
        Side::try_from_u8(self.side)
    }
}

/// A decoded view of an [`AnyEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A fill.
    Fill(&'a FillEvent),
    /// An order removal.
    Out(&'a OutEvent),
}

impl AnyEvent {
    /// Decodes the event by its kind tag.
    pub fn decode(&self) -> CoreResult<Event<'_>> {
        match self.kind {
            EVENT_KIND_FILL => Ok(Event::Fill(cast_ref(self))),
            EVENT_KIND_OUT => Ok(Event::Out(cast_ref(self))),
            _ => Err(CoreError::InvariantViolation),
        }
    }

    /// The account whose balances this event changes.
    pub fn affected_owner(&self) -> CoreResult<[u8; 32]> {
        Ok(match self.decode()? {
            Event::Fill(f) => f.maker,
            Event::Out(o) => o.owner,
        })
    }

    /// The sequence number stamped by the queue.
    #[must_use]
    pub fn seq_num(&self) -> u64 {
        self.data[0]
    }
}

impl From<FillEvent> for AnyEvent {
    fn from(e: FillEvent) -> Self {
        bytemuck::cast(e)
    }
}

impl From<OutEvent> for AnyEvent {
    fn from(e: OutEvent) -> Self {
        bytemuck::cast(e)
    }
}

/// Ring buffer of events. A zeroed queue is a valid empty queue.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct EventQueue {
    head: u32,
    count: u32,
    /// Sequence number assigned to the next pushed event.
    seq_num: u64,
    events: [AnyEvent; EVENT_QUEUE_CAPACITY],
}

impl EventQueue {
    /// Events waiting to be consumed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.count as usize
    }

    /// `true` when there is nothing to consume.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Remaining slots.
    #[must_use]
    pub fn free_capacity(&self) -> usize {
        EVENT_QUEUE_CAPACITY - self.len()
    }

    /// Total events ever pushed.
    #[must_use]
    pub fn seq_num(&self) -> u64 {
        self.seq_num
    }

    /// Appends an event, stamping its sequence number.
    pub fn push(&mut self, event: impl Into<AnyEvent>) -> CoreResult<u64> {
        if self.free_capacity() == 0 {
            return Err(CoreError::EventQueueFull);
        }
        let mut event = event.into();
        let seq = self.seq_num;
        event.data[0] = seq;
        let slot = (self.head as usize + self.len()) % EVENT_QUEUE_CAPACITY;
        self.events[slot] = event;
        self.count += 1;
        self.seq_num = seq.checked_add(1).ok_or(CoreError::Overflow)?;
        Ok(seq)
    }

    /// The oldest event.
    #[must_use]
    pub fn peek_front(&self) -> Option<&AnyEvent> {
        (!self.is_empty()).then(|| &self.events[self.head as usize])
    }

    /// Removes the oldest event.
    pub fn pop_front(&mut self) -> CoreResult<AnyEvent> {
        if self.is_empty() {
            return Err(CoreError::EventQueueEmpty);
        }
        let event = self.events[self.head as usize];
        // `EVENT_QUEUE_CAPACITY` fits in a u32.
        #[allow(clippy::cast_possible_truncation)]
        let next = ((self.head as usize + 1) % EVENT_QUEUE_CAPACITY) as u32;
        self.head = next;
        self.count -= 1;
        Ok(event)
    }

    /// Iterates pending events oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &AnyEvent> {
        (0..self.len()).map(move |i| &self.events[(self.head as usize + i) % EVENT_QUEUE_CAPACITY])
    }

    /// Iterates pending events with `seq_num >= seq`, oldest first.
    ///
    /// Costs `O(returned events)`, not `O(queue length)`: pending events have
    /// consecutive sequence numbers ending at `self.seq_num() - 1`, so the
    /// start offset is computed directly.
    pub fn iter_since(&self, seq: u64) -> impl Iterator<Item = &AnyEvent> {
        let newer = usize::try_from(self.seq_num.saturating_sub(seq))
            .unwrap_or(usize::MAX)
            .min(self.len());
        let skip = self.len() - newer;
        (skip..self.len())
            .map(move |i| &self.events[(self.head as usize + i) % EVENT_QUEUE_CAPACITY])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(qty: u64) -> OutEvent {
        OutEvent::new(Side::Bid, OutReason::Evicted, 1, [1; 32], 99, 5, qty)
    }

    #[test]
    fn push_pop_wraps_around() {
        let mut q: Box<EventQueue> = bytemuck::zeroed_box();
        assert_eq!(q.pop_front().unwrap_err(), CoreError::EventQueueEmpty);
        for round in 0..3u64 {
            for i in 0..EVENT_QUEUE_CAPACITY as u64 {
                q.push(out(i)).unwrap();
            }
            assert_eq!(q.push(out(0)), Err(CoreError::EventQueueFull));
            for i in 0..EVENT_QUEUE_CAPACITY as u64 {
                let e = q.pop_front().unwrap();
                assert_eq!(e.seq_num(), round * EVENT_QUEUE_CAPACITY as u64 + i);
                match e.decode().unwrap() {
                    Event::Out(o) => assert_eq!(o.quantity, i),
                    Event::Fill(_) => panic!("expected out"),
                }
            }
        }
        assert!(q.is_empty());
    }

    #[test]
    fn iter_since_returns_only_newer_events() {
        let mut q: Box<EventQueue> = bytemuck::zeroed_box();
        // Wrap the ring first so offsets cross the end of the buffer.
        for i in 0..EVENT_QUEUE_CAPACITY as u64 - 3 {
            q.push(out(i)).unwrap();
            q.pop_front().unwrap();
        }
        for i in 0..10 {
            q.push(out(i)).unwrap();
        }
        let first_new = q.seq_num() - 4;
        let got: Vec<u64> = q.iter_since(first_new).map(AnyEvent::seq_num).collect();
        assert_eq!(got, (first_new..q.seq_num()).collect::<Vec<_>>());
        assert_eq!(q.iter_since(q.seq_num()).count(), 0);
        assert_eq!(q.iter_since(0).count(), 10, "clamped to pending events");
    }

    #[test]
    fn fill_roundtrip() {
        let mut q: Box<EventQueue> = bytemuck::zeroed_box();
        let f = FillEvent::new(Side::Ask, true, 7, [2; 32], [3; 32], 11, 12, 13, 14, 15, 16);
        q.push(f).unwrap();
        assert_eq!(q.iter().count(), 1);
        let e = *q.peek_front().unwrap();
        match e.decode().unwrap() {
            Event::Fill(g) => {
                assert_eq!(g.taker_side().unwrap(), Side::Ask);
                assert_eq!(g.maker_order_id.get(), 11);
                assert_eq!(g.maker_qty_before, 16);
            }
            Event::Out(_) => panic!("expected fill"),
        }
        assert_eq!(e.affected_owner().unwrap(), [2; 32]);
    }
}
