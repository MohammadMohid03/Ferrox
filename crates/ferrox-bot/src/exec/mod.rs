//! Transaction pipeline.
//!
//! For each submission:
//! 1. **Priority fee**: a percentile of `getRecentPrioritizationFees` over
//!    the accounts the transaction writes, clamped to the configured range.
//! 2. **Simulate** with the maximum compute limit. A failing simulation is
//!    never sent; the error and logs are returned.
//! 3. **Compute limit**: the simulated usage plus a margin, so the fee is
//!    paid on what is used rather than the default 200k per instruction.
//! 4. **Send and resend** the same signed transaction every
//!    `resend_interval` until it is confirmed, fails on chain, or its
//!    blockhash expires (block height past `lastValidBlockHeight`).
//! 5. **Re-sign only after expiry.** After a final status check, a new
//!    blockhash is fetched and the cycle repeats, up to `max_resigns`
//!    times. Re-signing while the old transaction could still land could
//!    execute the same intent twice; this ordering rules that out.
//!
//! Sending requires a [`NonMainnet`] proof, so it cannot be reached
//! without the cluster check.

pub mod budget;
#[cfg(feature = "jito")]
pub mod jito;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anchor_lang::solana_program::instruction::Instruction;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::Transaction;
use tracing::{debug, warn};

use crate::guard::NonMainnet;
use crate::rpc::{ChainRpc, RpcError};
use crate::telemetry;

/// Pipeline settings.
#[derive(Clone, Debug)]
pub struct ExecSettings {
    /// Fee percentile (0–100).
    pub fee_percentile: u8,
    /// Fee floor (micro-lamports per CU).
    pub min_fee: u64,
    /// Fee cap.
    pub max_fee: u64,
    /// Compute-limit headroom.
    pub cu_margin_pct: u32,
    /// Resend interval.
    pub resend_interval: Duration,
    /// Re-signs after expiry.
    pub max_resigns: u32,
}

impl From<&crate::config::ExecutionConfig> for ExecSettings {
    fn from(c: &crate::config::ExecutionConfig) -> Self {
        Self {
            fee_percentile: c.priority_fee_percentile,
            min_fee: c.min_priority_fee,
            max_fee: c.max_priority_fee,
            cu_margin_pct: c.cu_margin_pct,
            resend_interval: Duration::from_millis(c.resend_interval_ms),
            max_resigns: c.max_resigns,
        }
    }
}

/// A confirmed transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmed {
    /// Signature.
    pub signature: Signature,
    /// Slot.
    pub slot: u64,
    /// Blockhashes used (1 = first try).
    pub rounds: u32,
    /// Compute-unit limit requested.
    pub cu_limit: u32,
    /// Priority fee paid (micro-lamports per CU).
    pub priority_fee: u64,
}

/// Why a submission did not confirm.
#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    /// RPC failure.
    #[error(transparent)]
    Rpc(#[from] RpcError),
    /// Simulation failed; nothing was sent.
    #[error("simulation failed: {err}")]
    Simulation {
        /// Error.
        err: String,
        /// Program logs.
        logs: Vec<String>,
    },
    /// Landed but failed.
    #[error("transaction {signature} failed: {err}")]
    Failed {
        /// Signature.
        signature: Signature,
        /// Error.
        err: String,
    },
    /// Every blockhash expired without confirmation.
    #[error("not confirmed after {0} blockhashes")]
    Expired(u32),
    /// Bundle submission failed.
    #[error("bundle: {0}")]
    Bundle(String),
}

impl ExecError {
    fn label(&self) -> &'static str {
        match self {
            Self::Rpc(_) => "rpc_error",
            Self::Simulation { .. } => "simulation_failed",
            Self::Failed { .. } => "failed",
            Self::Expired(_) => "expired",
            Self::Bundle(_) => "bundle_error",
        }
    }
}

/// Sends transactions for one payer.
pub struct Executor<R> {
    rpc: Arc<R>,
    payer: Arc<Keypair>,
    settings: ExecSettings,
    #[cfg(feature = "jito")]
    jito: Option<jito::JitoClient>,
    _cluster: NonMainnet,
}

impl<R: ChainRpc> Executor<R> {
    /// Creates an executor. `cluster` proves the mainnet check passed.
    pub fn new(
        rpc: Arc<R>,
        payer: Arc<Keypair>,
        settings: ExecSettings,
        cluster: NonMainnet,
    ) -> Self {
        Self {
            rpc,
            payer,
            settings,
            #[cfg(feature = "jito")]
            jito: None,
            _cluster: cluster,
        }
    }

    /// Routes submissions through a Jito block engine as single-transaction
    /// bundles (with a tip instruction appended).
    #[cfg(feature = "jito")]
    pub fn with_jito(mut self, client: jito::JitoClient) -> Self {
        self.jito = Some(client);
        self
    }

    /// The fee payer.
    pub fn payer(&self) -> &Keypair {
        &self.payer
    }

    fn build(
        &self,
        ixs: &[Instruction],
        cu: u32,
        fee: u64,
        blockhash: Hash,
        extra: &[&Keypair],
    ) -> Transaction {
        let mut all = Vec::with_capacity(ixs.len() + 3);
        all.push(budget::set_compute_unit_limit(cu));
        all.push(budget::set_compute_unit_price(fee));
        all.extend_from_slice(ixs);
        #[cfg(feature = "jito")]
        if let Some(j) = &self.jito {
            all.push(j.tip_instruction(&self.payer.pubkey()));
        }
        let mut signers: Vec<&Keypair> = Vec::with_capacity(1 + extra.len());
        signers.push(&self.payer);
        signers.extend_from_slice(extra);
        Transaction::new_signed_with_payer(&all, Some(&self.payer.pubkey()), &signers, blockhash)
    }

    async fn transmit(&self, tx: &Transaction) -> Result<(), ExecError> {
        #[cfg(feature = "jito")]
        if let Some(j) = &self.jito {
            return j.send_bundle(std::slice::from_ref(tx)).await.map(|_| ());
        }
        self.rpc.send(tx).await?;
        Ok(())
    }

    /// Submits `ixs` (plus compute-budget instructions) signed by the payer
    /// and `extra` signers, and waits for confirmation.
    pub async fn submit(
        &self,
        ixs: &[Instruction],
        extra: &[&Keypair],
    ) -> Result<Confirmed, ExecError> {
        let started = Instant::now();
        let result = self.submit_inner(ixs, extra).await;
        let label = match &result {
            Ok(_) => "confirmed",
            Err(e) => e.label(),
        };
        metrics::counter!(telemetry::TX, "result" => label).increment(1);
        metrics::histogram!(telemetry::TX_SECONDS, "result" => label)
            .record(started.elapsed().as_secs_f64());
        result
    }

    async fn submit_inner(
        &self,
        ixs: &[Instruction],
        extra: &[&Keypair],
    ) -> Result<Confirmed, ExecError> {
        let s = &self.settings;
        let fee = match self
            .rpc
            .priority_fees(&budget::writable_accounts(ixs))
            .await
        {
            Ok(samples) => {
                budget::pick_priority_fee(samples, s.fee_percentile, s.min_fee, s.max_fee)
            }
            Err(e) => {
                warn!(error = %e, "priority fee lookup failed; using the floor");
                s.min_fee
            }
        };
        metrics::gauge!(telemetry::PRIORITY_FEE).set(fee as f64);

        for round in 1..=s.max_resigns.saturating_add(1) {
            let (blockhash, last_valid) = self.rpc.latest_blockhash().await?;
            let probe = self.build(ixs, budget::MAX_COMPUTE_UNITS, fee, blockhash, extra);
            let sim = self.rpc.simulate(&probe).await?;
            if let Some(err) = sim.err {
                return Err(ExecError::Simulation {
                    err,
                    logs: sim.logs,
                });
            }
            let cu = budget::compute_limit(
                sim.units.unwrap_or(u64::from(budget::MAX_COMPUTE_UNITS)),
                s.cu_margin_pct,
            );
            let tx = self.build(ixs, cu, fee, blockhash, extra);
            let signature = tx.signatures[0];
            debug!(%signature, round, cu, fee, "sending");

            if let Err(e) = self.transmit(&tx).await {
                warn!(error = %e, "send failed; will resend");
            }
            loop {
                tokio::time::sleep(s.resend_interval).await;
                if let Some(done) = self.check(signature, round, cu, fee).await? {
                    return done;
                }
                if self.rpc.block_height().await? > last_valid {
                    // Expired: it can no longer land. One last look in case
                    // it landed just before expiry, then re-sign.
                    if let Some(done) = self.check(signature, round, cu, fee).await? {
                        return done;
                    }
                    warn!(%signature, round, "blockhash expired unconfirmed");
                    break;
                }
                if let Err(e) = self.transmit(&tx).await {
                    debug!(error = %e, "resend failed");
                }
            }
        }
        Err(ExecError::Expired(s.max_resigns.saturating_add(1)))
    }

    async fn check(
        &self,
        signature: Signature,
        rounds: u32,
        cu_limit: u32,
        priority_fee: u64,
    ) -> Result<Option<Result<Confirmed, ExecError>>, ExecError> {
        let status = self
            .rpc
            .statuses(&[signature])
            .await?
            .into_iter()
            .next()
            .flatten();
        Ok(match status {
            Some(st) if st.err.is_some() => Some(Err(ExecError::Failed {
                signature,
                err: st.err.unwrap_or_default(),
            })),
            Some(st) if st.confirmed => Some(Ok(Confirmed {
                signature,
                slot: st.slot,
                rounds,
                cu_limit,
                priority_fee,
            })),
            _ => None,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rpc::{Accounts, Simulation, TxStatus};
    use anchor_lang::prelude::Pubkey;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Scripted RPC. Block height advances by one per `block_height` call.
    #[derive(Default)]
    pub(crate) struct MockRpc {
        pub height: Mutex<u64>,
        pub valid_for: u64,
        pub fees: Vec<u64>,
        pub sim: Mutex<VecDeque<Simulation>>,
        /// Statuses returned for each status poll, in order (then `None`).
        pub statuses: Mutex<VecDeque<Option<TxStatus>>>,
        pub sent: Mutex<Vec<Transaction>>,
        pub blockhashes: Mutex<u8>,
        pub accounts: Mutex<Vec<Option<Vec<u8>>>>,
    }

    impl ChainRpc for MockRpc {
        async fn genesis_hash(&self) -> Result<Hash, RpcError> {
            Ok(Hash::new_from_array([1; 32]))
        }
        async fn latest_blockhash(&self) -> Result<(Hash, u64), RpcError> {
            let mut n = self.blockhashes.lock().unwrap();
            *n += 1;
            Ok((
                Hash::new_from_array([*n; 32]),
                *self.height.lock().unwrap() + self.valid_for,
            ))
        }
        async fn block_height(&self) -> Result<u64, RpcError> {
            let mut h = self.height.lock().unwrap();
            *h += 1;
            Ok(*h)
        }
        async fn simulate(&self, _tx: &Transaction) -> Result<Simulation, RpcError> {
            Ok(self.sim.lock().unwrap().pop_front().unwrap_or(Simulation {
                units: Some(50_000),
                ..Default::default()
            }))
        }
        async fn priority_fees(&self, _a: &[Pubkey]) -> Result<Vec<u64>, RpcError> {
            Ok(self.fees.clone())
        }
        async fn send(&self, tx: &Transaction) -> Result<Signature, RpcError> {
            self.sent.lock().unwrap().push(tx.clone());
            Ok(tx.signatures[0])
        }
        async fn statuses(&self, sigs: &[Signature]) -> Result<Vec<Option<TxStatus>>, RpcError> {
            Ok(vec![
                self.statuses.lock().unwrap().pop_front().flatten();
                sigs.len()
            ])
        }
        async fn accounts(&self, keys: &[Pubkey]) -> Result<Accounts, RpcError> {
            let data = self.accounts.lock().unwrap().clone();
            let data = if data.is_empty() {
                vec![None; keys.len()]
            } else {
                data
            };
            let owners = data
                .iter()
                .map(|d| d.as_ref().map(|_| Pubkey::default()))
                .collect();
            Ok(Accounts {
                slot: 1,
                data,
                owners,
            })
        }
    }

    fn settings() -> ExecSettings {
        ExecSettings {
            fee_percentile: 50,
            min_fee: 1,
            max_fee: 1_000,
            cu_margin_pct: 20,
            resend_interval: Duration::from_millis(1),
            max_resigns: 2,
        }
    }

    fn ix() -> Instruction {
        use anchor_lang::solana_program::instruction::AccountMeta;
        Instruction {
            program_id: Pubkey::new_unique(),
            accounts: vec![AccountMeta::new(Pubkey::new_unique(), false)],
            data: vec![1],
        }
    }

    fn exec(rpc: MockRpc) -> (Arc<MockRpc>, Executor<MockRpc>) {
        let rpc = Arc::new(rpc);
        let e = Executor::new(
            rpc.clone(),
            Arc::new(Keypair::new()),
            settings(),
            NonMainnet::for_tests(),
        );
        (rpc, e)
    }

    fn confirmed() -> Option<TxStatus> {
        Some(TxStatus {
            slot: 9,
            err: None,
            confirmed: true,
        })
    }

    #[tokio::test]
    async fn confirms_with_budget_instructions() {
        let (rpc, e) = exec(MockRpc {
            valid_for: 100,
            fees: vec![10, 20, 30, 5_000],
            statuses: Mutex::new([None, confirmed()].into()),
            ..Default::default()
        });
        let c = e.submit(&[ix()], &[]).await.unwrap();
        assert_eq!(
            (c.slot, c.rounds, c.cu_limit, c.priority_fee),
            (9, 1, 61_000, 20)
        );
        let sent = rpc.sent.lock().unwrap();
        // Sent once, resent once while pending; same signature both times.
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].signatures, sent[1].signatures);
        let msg = &sent[0].message;
        let prog = |i: usize| msg.account_keys[usize::from(msg.instructions[i].program_id_index)];
        assert_eq!(prog(0), budget::COMPUTE_BUDGET_PROGRAM);
        assert_eq!(
            msg.instructions[0].data,
            budget::set_compute_unit_limit(61_000).data
        );
        assert_eq!(
            msg.instructions[1].data,
            budget::set_compute_unit_price(20).data
        );
    }

    #[tokio::test]
    async fn failing_simulation_is_never_sent() {
        let sim = Simulation {
            units: Some(1),
            err: Some("custom 6001".into()),
            logs: vec!["log".into()],
        };
        let (rpc, e) = exec(MockRpc {
            valid_for: 100,
            sim: Mutex::new([sim].into()),
            ..Default::default()
        });
        let err = e.submit(&[ix()], &[]).await.unwrap_err();
        assert!(matches!(err, ExecError::Simulation { ref logs, .. } if logs == &["log"]));
        assert!(rpc.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn resigns_only_after_expiry() {
        // Valid for 2 blocks; never confirms in round 1, confirms in round 2.
        let mut statuses: VecDeque<Option<TxStatus>> = VecDeque::new();
        statuses.extend([None, None, None, None]); // round 1: polls + final check
        statuses.push_back(confirmed());
        let (rpc, e) = exec(MockRpc {
            valid_for: 2,
            statuses: Mutex::new(statuses),
            ..Default::default()
        });
        let c = e.submit(&[ix()], &[]).await.unwrap();
        assert_eq!(c.rounds, 2);
        let sent = rpc.sent.lock().unwrap();
        let sigs: Vec<_> = sent.iter().map(|t| t.signatures[0]).collect();
        let first = sigs[0];
        let switch = sigs.iter().position(|s| *s != first).unwrap();
        // Every send before the switch is the original transaction; the new
        // one uses a different blockhash.
        assert!(sigs[..switch].iter().all(|s| *s == first));
        assert_ne!(
            sent[0].message.recent_blockhash,
            sent[switch].message.recent_blockhash
        );
        assert_eq!(c.signature, sigs[switch]);
    }

    #[tokio::test]
    async fn gives_up_after_max_resigns_and_reports_failures() {
        let (_, e) = exec(MockRpc {
            valid_for: 1,
            ..Default::default()
        });
        assert!(matches!(
            e.submit(&[ix()], &[]).await,
            Err(ExecError::Expired(3))
        ));

        let failed = Some(TxStatus {
            slot: 3,
            err: Some("InstructionError".into()),
            confirmed: true,
        });
        let (_, e) = exec(MockRpc {
            valid_for: 100,
            statuses: Mutex::new([failed].into()),
            ..Default::default()
        });
        assert!(matches!(
            e.submit(&[ix()], &[]).await,
            Err(ExecError::Failed { .. })
        ));
    }
}
