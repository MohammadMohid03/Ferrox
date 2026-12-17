//! Decoding of the program's indexed (self-CPI) events.
//!
//! The program delivers [`MarketInitialized`], [`OrderPlaced`] and
//! [`OrdersCancelled`] as the data of an inner instruction it sends to
//! itself (see `ferrox_clob::events`). The data is laid out as:
//!
//! ```text
//! [EVENT_IX_TAG_LE: 8 bytes][event discriminator: 8 bytes][borsh event]
//! ```
//!
//! # Authenticity
//!
//! Only the program can produce such an inner instruction. Its event
//! handler requires the `__event_authority` PDA to sign, and only the program
//! can sign for its PDA. A caller must still check that:
//! - the inner instruction's program id is [`crate::PROGRAM_ID`], and
//! - the transaction succeeded. Failed transactions are not recorded on chain,
//!   but RPC still returns them with their inner instructions.

use anchor_lang::event::EVENT_IX_TAG_LE;
use anchor_lang::{AnchorDeserialize, Discriminator};
pub use ferrox_clob::events::{
    cancel_reason, FillRecord, MarketInitialized, OrderPlaced, OrdersCancelled, RemovedOrder,
};

/// An event the indexer consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexedEvent {
    /// A market was created.
    MarketInitialized(MarketInitialized),
    /// An order was placed, with its fills and removed orders.
    OrderPlaced(OrderPlaced),
    /// Orders were cancelled by their owner.
    OrdersCancelled(OrdersCancelled),
}

/// Why event data could not be decoded.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// The event discriminator matches no known event (program/SDK mismatch).
    #[error("unknown event discriminator {0:02x?}")]
    UnknownEvent([u8; 8]),
    /// The payload is not a valid encoding of the event.
    #[error("malformed {event} payload: {reason}")]
    Malformed {
        /// Event name.
        event: &'static str,
        /// Decoder message.
        reason: String,
    },
}

fn decode<E: AnchorDeserialize>(name: &'static str, mut payload: &[u8]) -> Result<E, DecodeError> {
    let event = E::deserialize(&mut payload).map_err(|e| DecodeError::Malformed {
        event: name,
        reason: e.to_string(),
    })?;
    if payload.is_empty() {
        Ok(event)
    } else {
        Err(DecodeError::Malformed {
            event: name,
            reason: format!("{} trailing bytes", payload.len()),
        })
    }
}

/// Decodes the data of one of the program's instructions.
///
/// Returns `Ok(None)` when the data is not an event (an ordinary instruction
/// of this program). Returns an error when it is an event but cannot be
/// decoded, which means the program and this SDK are out of step. The
/// indexer must stop rather than skip data in that case.
pub fn decode_event_ix(data: &[u8]) -> Result<Option<IndexedEvent>, DecodeError> {
    let Some(rest) = data.strip_prefix(EVENT_IX_TAG_LE) else {
        return Ok(None);
    };
    let Some((disc, payload)) = rest.split_first_chunk::<8>() else {
        return Err(DecodeError::Malformed {
            event: "event",
            reason: "missing discriminator".into(),
        });
    };
    let event = match disc.as_slice() {
        d if d == MarketInitialized::DISCRIMINATOR => {
            IndexedEvent::MarketInitialized(decode("MarketInitialized", payload)?)
        }
        d if d == OrderPlaced::DISCRIMINATOR => {
            IndexedEvent::OrderPlaced(decode("OrderPlaced", payload)?)
        }
        d if d == OrdersCancelled::DISCRIMINATOR => {
            IndexedEvent::OrdersCancelled(decode("OrdersCancelled", payload)?)
        }
        _ => return Err(DecodeError::UnknownEvent(*disc)),
    };
    Ok(Some(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;
    use anchor_lang::Event;

    fn wrap(event_data: Vec<u8>) -> Vec<u8> {
        let mut v = EVENT_IX_TAG_LE.to_vec();
        v.extend(event_data);
        v
    }

    fn sample() -> OrdersCancelled {
        OrdersCancelled {
            market: Pubkey::new_unique(),
            timestamp: 7,
            orders: vec![RemovedOrder {
                open_orders: Pubkey::new_unique(),
                order_id: 1 << 70,
                client_order_id: 9,
                side: 1,
                base_lots: 5,
                reason: cancel_reason::OWNER,
            }],
        }
    }

    #[test]
    fn roundtrip() {
        let ev = sample();
        let got = decode_event_ix(&wrap(ev.data())).unwrap();
        assert_eq!(got, Some(IndexedEvent::OrdersCancelled(ev)));
    }

    #[test]
    fn ordinary_instruction_is_not_an_event() {
        assert_eq!(decode_event_ix(&[1, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap(), None);
        assert_eq!(decode_event_ix(&[]).unwrap(), None);
    }

    #[test]
    fn rejects_unknown_truncated_and_trailing() {
        assert!(matches!(
            decode_event_ix(&wrap(vec![0xAB; 8])),
            Err(DecodeError::UnknownEvent(_))
        ));
        let mut data = wrap(sample().data());
        data.pop();
        assert!(matches!(
            decode_event_ix(&data),
            Err(DecodeError::Malformed { .. })
        ));
        let mut data = wrap(sample().data());
        data.push(0);
        assert!(matches!(
            decode_event_ix(&data),
            Err(DecodeError::Malformed { .. })
        ));
        assert!(matches!(
            decode_event_ix(&wrap(vec![1, 2])),
            Err(DecodeError::Malformed { .. })
        ));
    }
}
