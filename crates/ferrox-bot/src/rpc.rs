//! The chain operations the bot uses, behind a trait so the transaction
//! pipeline and the trading loops can be tested against a scripted mock.

use std::future::Future;

use anchor_lang::prelude::Pubkey;
use solana_commitment_config::CommitmentConfig;
use solana_hash::Hash;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_rpc_client_api::config::{RpcSendTransactionConfig, RpcSimulateTransactionConfig};
use solana_signature::Signature;
use solana_transaction::Transaction;

/// An RPC failure.
#[derive(Debug, thiserror::Error)]
#[error("rpc {op} failed: {message}")]
pub struct RpcError {
    /// Operation.
    pub op: &'static str,
    /// Cause.
    pub message: String,
}

impl RpcError {
    fn from(op: &'static str) -> impl FnOnce(solana_rpc_client_api::client_error::Error) -> Self {
        move |e| Self {
            op,
            message: redact_urls(&e.to_string()),
        }
    }
}

/// Replaces every `http(s)://…` in `s`: HTTP client errors include the
/// request URL, and RPC URLs often carry a provider API key.
pub fn redact_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = ["http://", "https://"]
        .iter()
        .filter_map(|p| rest.find(p))
        .min()
    {
        out.push_str(&rest[..i]);
        out.push_str("<url>");
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ','))
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod redact_tests {
    #[test]
    fn urls_are_removed() {
        assert_eq!(
            super::redact_urls(
                "error sending request for url (https://rpc.example/?api-key=SECRET): timed out"
            ),
            "error sending request for url (<url>): timed out"
        );
        assert_eq!(
            super::redact_urls("a http://x b https://y"),
            "a <url> b <url>"
        );
        assert_eq!(super::redact_urls("no urls"), "no urls");
    }
}

/// Result of a simulation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Simulation {
    /// Compute units consumed.
    pub units: Option<u64>,
    /// Error, if the transaction would fail.
    pub err: Option<String>,
    /// Program logs (for diagnosing failures).
    pub logs: Vec<String>,
}

/// Status of a sent transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxStatus {
    /// Slot it landed in.
    pub slot: u64,
    /// Execution error, if it failed on chain.
    pub err: Option<String>,
    /// Whether it reached `confirmed`.
    pub confirmed: bool,
}

/// Accounts read atomically at one slot.
#[derive(Clone, Debug, Default)]
pub struct Accounts {
    /// Slot of the read.
    pub slot: u64,
    /// Data of each requested account (`None` if missing).
    pub data: Vec<Option<Vec<u8>>>,
    /// Owner program of each account (`None` if missing).
    pub owners: Vec<Option<Pubkey>>,
}

/// Chain access used by the bot.
pub trait ChainRpc: Send + Sync {
    /// Genesis hash (identifies the cluster).
    fn genesis_hash(&self) -> impl Future<Output = Result<Hash, RpcError>> + Send;
    /// Latest blockhash and the last block height at which it is valid.
    fn latest_blockhash(&self) -> impl Future<Output = Result<(Hash, u64), RpcError>> + Send;
    /// Current block height.
    fn block_height(&self) -> impl Future<Output = Result<u64, RpcError>> + Send;
    /// Simulates without signature verification.
    fn simulate(
        &self,
        tx: &Transaction,
    ) -> impl Future<Output = Result<Simulation, RpcError>> + Send;
    /// Recent prioritization fees (micro-lamports per CU) paid by
    /// transactions writing `accounts`.
    fn priority_fees(
        &self,
        accounts: &[Pubkey],
    ) -> impl Future<Output = Result<Vec<u64>, RpcError>> + Send;
    /// Sends without preflight or node-side retries (the pipeline retries).
    fn send(&self, tx: &Transaction) -> impl Future<Output = Result<Signature, RpcError>> + Send;
    /// Statuses of `signatures`.
    fn statuses(
        &self,
        signatures: &[Signature],
    ) -> impl Future<Output = Result<Vec<Option<TxStatus>>, RpcError>> + Send;
    /// Several accounts at one slot.
    fn accounts(&self, keys: &[Pubkey]) -> impl Future<Output = Result<Accounts, RpcError>> + Send;
}

/// [`ChainRpc`] over a JSON-RPC node.
pub struct Rpc {
    client: RpcClient,
    commitment: CommitmentConfig,
}

impl Rpc {
    /// Connects at `confirmed` commitment.
    pub fn new(url: String) -> Self {
        let commitment = CommitmentConfig::confirmed();
        Self {
            client: RpcClient::new_with_commitment(url, commitment),
            commitment,
        }
    }
}

impl ChainRpc for Rpc {
    async fn genesis_hash(&self) -> Result<Hash, RpcError> {
        self.client
            .get_genesis_hash()
            .await
            .map_err(RpcError::from("getGenesisHash"))
    }

    async fn latest_blockhash(&self) -> Result<(Hash, u64), RpcError> {
        self.client
            .get_latest_blockhash_with_commitment(self.commitment)
            .await
            .map_err(RpcError::from("getLatestBlockhash"))
    }

    async fn block_height(&self) -> Result<u64, RpcError> {
        self.client
            .get_block_height_with_commitment(self.commitment)
            .await
            .map_err(RpcError::from("getBlockHeight"))
    }

    async fn simulate(&self, tx: &Transaction) -> Result<Simulation, RpcError> {
        let config = RpcSimulateTransactionConfig {
            sig_verify: false,
            commitment: Some(self.commitment),
            ..RpcSimulateTransactionConfig::default()
        };
        let res = self
            .client
            .simulate_transaction_with_config(tx, config)
            .await
            .map_err(RpcError::from("simulateTransaction"))?
            .value;
        Ok(Simulation {
            units: res.units_consumed,
            err: res.err.map(|e| format!("{e:?}")),
            logs: res.logs.unwrap_or_default(),
        })
    }

    async fn priority_fees(&self, accounts: &[Pubkey]) -> Result<Vec<u64>, RpcError> {
        Ok(self
            .client
            .get_recent_prioritization_fees(accounts)
            .await
            .map_err(RpcError::from("getRecentPrioritizationFees"))?
            .into_iter()
            .map(|f| f.prioritization_fee)
            .collect())
    }

    async fn send(&self, tx: &Transaction) -> Result<Signature, RpcError> {
        let config = RpcSendTransactionConfig {
            skip_preflight: true,
            max_retries: Some(0),
            ..RpcSendTransactionConfig::default()
        };
        self.client
            .send_transaction_with_config(tx, config)
            .await
            .map_err(RpcError::from("sendTransaction"))
    }

    async fn statuses(&self, signatures: &[Signature]) -> Result<Vec<Option<TxStatus>>, RpcError> {
        let res = self
            .client
            .get_signature_statuses(signatures)
            .await
            .map_err(RpcError::from("getSignatureStatuses"))?
            .value;
        Ok(res
            .into_iter()
            .map(|s| {
                s.map(|s| TxStatus {
                    slot: s.slot,
                    confirmed: s.satisfies_commitment(CommitmentConfig::confirmed()),
                    err: s.err.map(|e| format!("{e:?}")),
                })
            })
            .collect())
    }

    async fn accounts(&self, keys: &[Pubkey]) -> Result<Accounts, RpcError> {
        let res = self
            .client
            .get_multiple_accounts_with_commitment(keys, self.commitment)
            .await
            .map_err(RpcError::from("getMultipleAccounts"))?;
        let owners = res
            .value
            .iter()
            .map(|a| a.as_ref().map(|a| a.owner))
            .collect();
        Ok(Accounts {
            slot: res.context.slot,
            data: res.value.into_iter().map(|a| a.map(|a| a.data)).collect(),
            owners,
        })
    }
}
