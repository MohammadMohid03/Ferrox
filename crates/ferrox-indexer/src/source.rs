//! Reading the chain over Solana JSON-RPC.
//!
//! # Why the WebSocket is only a wake-up signal
//!
//! `logsSubscribe` tells us *that* the program ran, but a dropped connection
//! loses notifications, and nothing guarantees their order within a slot.
//! So the indexer never ingests from it. Every ingestion pass asks
//! `getSignaturesForAddress` for the program's signatures newer than the
//! stored cursor. That returns them gap-free in ledger order, and the
//! subscription only triggers a pass early. A periodic poll covers a dead
//! socket. Backfill after a restart and live indexing are the same code path.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use futures_util::StreamExt;
use solana_commitment_config::CommitmentConfig;
use solana_pubsub_client::nonblocking::pubsub_client::PubsubClient;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client::rpc_client::GetConfirmedSignaturesForAddress2Config;
use solana_rpc_client_api::config::{
    RpcTransactionConfig, RpcTransactionLogsConfig, RpcTransactionLogsFilter,
};
use solana_rpc_client_api::request::RpcRequest;
use solana_signature::Signature;
use solana_transaction_status_client_types::option_serializer::OptionSerializer;
use solana_transaction_status_client_types::{
    EncodedConfirmedTransactionWithStatusMeta, UiInstruction, UiTransactionEncoding,
};
use tokio::sync::Notify;
use tracing::{debug, warn};

use crate::decode::{RawInner, RawTx};

/// Largest page `getSignaturesForAddress` returns.
const SIGNATURE_PAGE: usize = 1000;

/// A program transaction not yet indexed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigInfo {
    /// Base58 signature.
    pub signature: String,
    /// Slot.
    pub slot: u64,
    /// Whether it failed; failed transactions are not fetched.
    pub failed: bool,
}

/// Errors from the chain source. All are treated as transient by the
/// ingest loop (retry with backoff), except [`SourceError::Malformed`].
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    /// The RPC request failed.
    #[error("rpc {op}: {message}")]
    Rpc {
        /// Operation name (also the metric label).
        op: &'static str,
        /// Client error text.
        message: String,
    },
    /// The node returned data the indexer cannot interpret.
    #[error("malformed response for {signature}: {reason}")]
    Malformed {
        /// Transaction.
        signature: String,
        /// What was wrong.
        reason: String,
    },
}

fn rpc_err(op: &'static str) -> impl Fn(solana_rpc_client_api::client_error::Error) -> SourceError {
    move |e| {
        metrics::counter!(crate::telemetry::RPC_ERRORS, "op" => op).increment(1);
        SourceError::Rpc {
            op,
            message: e.to_string(),
        }
    }
}

/// Account data at a known slot.
#[derive(Debug)]
pub struct AccountsAt {
    /// Slot the node read the accounts at.
    pub slot: u64,
    /// Data of each requested account, `None` if it does not exist.
    pub data: Vec<Option<Vec<u8>>>,
}

/// The chain operations the indexer needs. Abstracted so ingestion logic
/// can be tested without a node.
pub trait ChainSource: Send + Sync {
    /// Current slot at the configured commitment.
    fn slot(&self) -> impl std::future::Future<Output = Result<u64, SourceError>> + Send;

    /// The program's signatures newer than `cursor`, oldest first. With no
    /// cursor, the whole history back to `start_slot` (inclusive).
    fn signatures_after(
        &self,
        cursor: Option<&str>,
        start_slot: u64,
    ) -> impl std::future::Future<Output = Result<Vec<SigInfo>, SourceError>> + Send;

    /// A confirmed transaction, or `None` if the node cannot serve it yet.
    fn transaction(
        &self,
        signature: &str,
    ) -> impl std::future::Future<Output = Result<Option<RawTx>, SourceError>> + Send;

    /// Several accounts' data, read atomically at one slot.
    fn accounts(
        &self,
        keys: &[Pubkey],
    ) -> impl std::future::Future<Output = Result<AccountsAt, SourceError>> + Send;
}

/// [`ChainSource`] backed by a JSON-RPC node.
pub struct RpcSource {
    client: RpcClient,
    program_id: Pubkey,
    commitment: CommitmentConfig,
}

impl RpcSource {
    /// Creates a source for `program_id` on the node at `url`.
    pub fn new(url: String, program_id: Pubkey, commitment: CommitmentConfig) -> Self {
        Self {
            client: RpcClient::new_with_timeout_and_commitment(
                url,
                Duration::from_secs(30),
                commitment,
            ),
            program_id,
            commitment,
        }
    }
}

fn parse_signature(s: &str) -> Result<Signature, SourceError> {
    Signature::from_str(s).map_err(|e| SourceError::Malformed {
        signature: s.to_string(),
        reason: format!("bad signature: {e}"),
    })
}

impl ChainSource for RpcSource {
    async fn slot(&self) -> Result<u64, SourceError> {
        self.client
            .get_slot_with_commitment(self.commitment)
            .await
            .map_err(rpc_err("get_slot"))
    }

    async fn signatures_after(
        &self,
        cursor: Option<&str>,
        start_slot: u64,
    ) -> Result<Vec<SigInfo>, SourceError> {
        let until = cursor.map(parse_signature).transpose()?;
        let mut before = None;
        let mut newest_first = Vec::new();
        loop {
            let page = self
                .client
                .get_signatures_for_address_with_config(
                    &self.program_id,
                    GetConfirmedSignaturesForAddress2Config {
                        before,
                        until,
                        limit: Some(SIGNATURE_PAGE),
                        commitment: Some(self.commitment),
                    },
                )
                .await
                .map_err(rpc_err("get_signatures_for_address"))?;
            let full = page.len() == SIGNATURE_PAGE;
            let mut reached_start = false;
            for s in page {
                if s.slot < start_slot {
                    reached_start = true;
                    break;
                }
                before = Some(parse_signature(&s.signature)?);
                newest_first.push(SigInfo {
                    signature: s.signature,
                    slot: s.slot,
                    failed: s.err.is_some(),
                });
            }
            if !full || reached_start {
                break;
            }
            debug!(fetched = newest_first.len(), "paging signatures");
        }
        newest_first.reverse();
        Ok(newest_first)
    }

    async fn transaction(&self, signature: &str) -> Result<Option<RawTx>, SourceError> {
        // `getTransaction` returns `null` for a transaction the node cannot
        // serve yet, so deserialize into an `Option` rather than matching on
        // error text.
        let config = RpcTransactionConfig {
            encoding: Some(UiTransactionEncoding::Base64),
            commitment: Some(self.commitment),
            max_supported_transaction_version: Some(0),
        };
        let tx: Option<EncodedConfirmedTransactionWithStatusMeta> = self
            .client
            .send(
                RpcRequest::GetTransaction,
                serde_json::json!([signature, config]),
            )
            .await
            .map_err(rpc_err("get_transaction"))?;
        match tx {
            Some(tx) => to_raw(signature, tx).map(Some),
            None => {
                // Signatures come from the same node at the same commitment,
                // so this is a short replication lag: retry on the next pass.
                debug!(signature, "transaction not yet available");
                Ok(None)
            }
        }
    }

    async fn accounts(&self, keys: &[Pubkey]) -> Result<AccountsAt, SourceError> {
        let response = self
            .client
            .get_multiple_accounts_with_commitment(keys, self.commitment)
            .await
            .map_err(rpc_err("get_multiple_accounts"))?;
        Ok(AccountsAt {
            slot: response.context.slot,
            data: response
                .value
                .into_iter()
                .map(|a| a.map(|a| a.data))
                .collect(),
        })
    }
}

/// Converts an RPC transaction into a [`RawTx`].
pub fn to_raw(
    signature: &str,
    tx: EncodedConfirmedTransactionWithStatusMeta,
) -> Result<RawTx, SourceError> {
    let malformed = |reason: &str| SourceError::Malformed {
        signature: signature.to_string(),
        reason: reason.to_string(),
    };
    let versioned = tx
        .transaction
        .transaction
        .decode()
        .ok_or_else(|| malformed("undecodable transaction"))?;
    let meta = tx
        .transaction
        .meta
        .ok_or_else(|| malformed("missing status meta"))?;

    let mut account_keys = versioned.message.static_account_keys().to_vec();
    if let OptionSerializer::Some(loaded) = meta.loaded_addresses {
        for key in loaded.writable.iter().chain(&loaded.readonly) {
            account_keys.push(Pubkey::from_str(key).map_err(|_| malformed("bad loaded address"))?);
        }
    }

    let mut inner = Vec::new();
    if let OptionSerializer::Some(groups) = meta.inner_instructions {
        for group in groups {
            for ix in group.instructions {
                let UiInstruction::Compiled(c) = ix else {
                    return Err(malformed("parsed inner instruction in base64 response"));
                };
                inner.push(RawInner {
                    outer_index: group.index,
                    program_id_index: c.program_id_index,
                    data: bs58::decode(&c.data)
                        .into_vec()
                        .map_err(|_| malformed("inner instruction data is not base58"))?,
                });
            }
        }
    } else if meta.err.is_none() {
        // Inner instructions are only omitted by nodes that do not record
        // them. Treating that as "no events" would silently lose data.
        return Err(malformed("node did not return inner instructions"));
    }

    Ok(RawTx {
        signature: signature.to_string(),
        slot: tx.slot,
        failed: meta.err.is_some(),
        account_keys,
        inner,
    })
}

/// Wakes the ingest loop whenever the program appears in a transaction.
///
/// Reconnects forever with capped exponential backoff. Missing a
/// notification only delays ingestion until the next poll (see the module
/// docs).
pub async fn watch_program_logs(
    ws_url: String,
    program_id: Pubkey,
    commitment: CommitmentConfig,
    wake: Arc<Notify>,
) {
    let mut backoff = Duration::from_millis(500);
    loop {
        match PubsubClient::new(ws_url.as_str()).await {
            Ok(client) => {
                match client
                    .logs_subscribe(
                        RpcTransactionLogsFilter::Mentions(vec![program_id.to_string()]),
                        RpcTransactionLogsConfig {
                            commitment: Some(commitment),
                        },
                    )
                    .await
                {
                    Ok((mut stream, unsubscribe)) => {
                        backoff = Duration::from_millis(500);
                        tracing::info!("subscribed to program logs");
                        while stream.next().await.is_some() {
                            wake.notify_one();
                        }
                        unsubscribe().await;
                        warn!("log subscription ended; reconnecting");
                    }
                    Err(e) => warn!(error = %e, "logs_subscribe failed"),
                }
            }
            Err(e) => warn!(error = %e, "websocket connect failed"),
        }
        metrics::counter!(crate::telemetry::RPC_ERRORS, "op" => "logs_subscribe").increment(1);
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}
