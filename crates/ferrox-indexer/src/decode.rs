//! Turning a fetched transaction into the program's indexed events.
//!
//! [`RawTx`] is a minimal, RPC-independent view of a confirmed transaction
//! (built in [`crate::source`]). [`decode_tx`] extracts the program's
//! self-CPI events from it in execution order. It is a pure function, so it
//! is tested without a node.

use anchor_lang::prelude::Pubkey;
use ferrox_client::events::{decode_event_ix, DecodeError, IndexedEvent};

/// One inner instruction, as recorded by the RPC node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawInner {
    /// Index of the top-level instruction that issued it.
    pub outer_index: u8,
    /// Index into [`RawTx::account_keys`] of the invoked program.
    pub program_id_index: u8,
    /// Instruction data.
    pub data: Vec<u8>,
}

/// The parts of a confirmed transaction the indexer needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawTx {
    /// First signature (base58): the transaction id.
    pub signature: String,
    /// Slot it landed in.
    pub slot: u64,
    /// Whether execution failed. A failed transaction changed nothing on
    /// chain, but RPC still reports its inner instructions up to the failure.
    pub failed: bool,
    /// Static keys followed by address-table keys (writable, then readonly),
    /// which is how compiled instructions index accounts.
    pub account_keys: Vec<Pubkey>,
    /// Inner instructions, in execution order.
    pub inner: Vec<RawInner>,
}

/// An indexed event and the exact bytes it was emitted as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedEvent {
    /// The decoded event.
    pub event: IndexedEvent,
    /// Discriminator + borsh payload (the inner instruction data without the
    /// event-CPI tag).
    pub data: Vec<u8>,
}

/// A transaction's events, ready to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTx {
    /// Transaction signature.
    pub signature: String,
    /// Slot.
    pub slot: u64,
    /// Events in execution order; the position is the event index.
    pub events: Vec<DecodedEvent>,
}

/// Why a transaction could not be decoded. Every variant means the data
/// does not match what this indexer understands, so ingestion stops rather
/// than skipping events.
#[derive(Debug, thiserror::Error)]
pub enum DecodeTxError {
    /// An inner instruction refers to an account index that does not exist.
    #[error("{signature}: program index {index} out of range ({len} keys)")]
    BadProgramIndex {
        /// Transaction.
        signature: String,
        /// Offending index.
        index: u8,
        /// Number of keys.
        len: usize,
    },
    /// The program emitted event data this build cannot decode.
    #[error("{signature}: {source}")]
    Event {
        /// Transaction.
        signature: String,
        /// Decoder error.
        #[source]
        source: DecodeError,
    },
}

/// Extracts the program's indexed events from `raw`.
///
/// Only inner instructions invoked on `program_id` are considered. The
/// program's event handler only accepts its own PDA-signed self-CPI, so such
/// an inner instruction with event data in a successful transaction is
/// authentic. Failed transactions yield no events.
pub fn decode_tx(raw: &RawTx, program_id: &Pubkey) -> Result<DecodedTx, DecodeTxError> {
    let mut events = Vec::new();
    if !raw.failed {
        for inner in &raw.inner {
            let program = raw
                .account_keys
                .get(usize::from(inner.program_id_index))
                .ok_or_else(|| DecodeTxError::BadProgramIndex {
                    signature: raw.signature.clone(),
                    index: inner.program_id_index,
                    len: raw.account_keys.len(),
                })?;
            if program != program_id {
                continue;
            }
            let decoded = decode_event_ix(&inner.data).map_err(|source| DecodeTxError::Event {
                signature: raw.signature.clone(),
                source,
            })?;
            if let Some(event) = decoded {
                let data = inner.data[anchor_lang::event::EVENT_IX_TAG_LE.len()..].to_vec();
                events.push(DecodedEvent { event, data });
            }
        }
    }
    Ok(DecodedTx {
        signature: raw.signature.clone(),
        slot: raw.slot,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::Event;
    use ferrox_client::events::OrdersCancelled;

    fn event_ix(ev: &OrdersCancelled) -> Vec<u8> {
        let mut v = anchor_lang::event::EVENT_IX_TAG_LE.to_vec();
        v.extend(ev.data());
        v
    }

    fn cancelled(ts: u64) -> OrdersCancelled {
        OrdersCancelled {
            market: Pubkey::new_unique(),
            timestamp: ts,
            orders: vec![],
        }
    }

    fn raw(inner: Vec<RawInner>, failed: bool) -> (RawTx, Pubkey) {
        let program = Pubkey::new_unique();
        let token = Pubkey::new_unique();
        (
            RawTx {
                signature: "sig".into(),
                slot: 42,
                failed,
                account_keys: vec![Pubkey::new_unique(), token, program],
                inner,
            },
            program,
        )
    }

    #[test]
    fn extracts_program_events_in_order_with_raw_bytes() {
        let (a, b) = (cancelled(1), cancelled(2));
        let (tx, program) = raw(
            vec![
                RawInner {
                    outer_index: 0,
                    program_id_index: 2,
                    data: event_ix(&a),
                },
                // A token-program CPI is ignored even if its bytes were an event.
                RawInner {
                    outer_index: 0,
                    program_id_index: 1,
                    data: event_ix(&a),
                },
                RawInner {
                    outer_index: 1,
                    program_id_index: 2,
                    data: event_ix(&b),
                },
            ],
            false,
        );
        let d = decode_tx(&tx, &program).unwrap();
        assert_eq!(d.slot, 42);
        assert_eq!(d.events.len(), 2);
        assert_eq!(d.events[0].event, IndexedEvent::OrdersCancelled(a.clone()));
        assert_eq!(d.events[1].event, IndexedEvent::OrdersCancelled(b));
        assert_eq!(d.events[0].data, a.data());
    }

    #[test]
    fn failed_transactions_yield_nothing() {
        let (tx, program) = raw(
            vec![RawInner {
                outer_index: 0,
                program_id_index: 2,
                data: event_ix(&cancelled(1)),
            }],
            true,
        );
        assert!(decode_tx(&tx, &program).unwrap().events.is_empty());
    }

    #[test]
    fn non_event_program_instructions_are_skipped() {
        let (tx, program) = raw(
            vec![RawInner {
                outer_index: 0,
                program_id_index: 2,
                data: vec![9; 12],
            }],
            false,
        );
        assert!(decode_tx(&tx, &program).unwrap().events.is_empty());
    }

    #[test]
    fn undecodable_event_and_bad_index_are_errors() {
        let mut bad = anchor_lang::event::EVENT_IX_TAG_LE.to_vec();
        bad.extend([0xEE; 8]);
        let (tx, program) = raw(
            vec![RawInner {
                outer_index: 0,
                program_id_index: 2,
                data: bad,
            }],
            false,
        );
        assert!(matches!(
            decode_tx(&tx, &program),
            Err(DecodeTxError::Event { .. })
        ));
        let (tx, program) = raw(
            vec![RawInner {
                outer_index: 0,
                program_id_index: 9,
                data: vec![],
            }],
            false,
        );
        assert!(matches!(
            decode_tx(&tx, &program),
            Err(DecodeTxError::BadProgramIndex { .. })
        ));
    }
}
