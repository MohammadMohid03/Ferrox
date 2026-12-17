//! The ingestion loop.
//!
//! Each pass:
//! 1. reads the cursor (the last indexed signature);
//! 2. lists the program's signatures after it, oldest first;
//! 3. fetches those transactions concurrently, but applies them strictly in
//!    order, one database transaction each.
//!
//! Passes run on startup, on every log-subscription wake-up, and on a timer,
//! so backfill after a restart and live indexing share one code path. A pass
//! that hits an error stops at the failing transaction. The next pass
//! retries from the cursor, which only ever advances in a committed
//! transaction.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use futures_util::{stream, StreamExt, TryStreamExt};
use sqlx::PgPool;
use tokio::sync::{watch, Notify};
use tracing::{info, info_span, warn, Instrument};

use crate::decode::{decode_tx, DecodeTxError};
use crate::source::{ChainSource, SourceError};
use crate::store::{self, StoreError};
use crate::telemetry;

/// Ingestion settings.
#[derive(Clone, Debug)]
pub struct IngestConfig {
    /// Program to index.
    pub program_id: Pubkey,
    /// On a first run (no cursor), ignore history before this slot.
    pub start_slot: u64,
    /// Poll interval when no wake-up arrives.
    pub poll_interval: Duration,
    /// Transactions fetched concurrently.
    pub fetch_concurrency: usize,
}

/// Why a pass stopped.
#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    /// RPC failure (transient).
    #[error(transparent)]
    Source(#[from] SourceError),
    /// Database failure.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Data this build cannot decode: needs operator attention.
    #[error(transparent)]
    Decode(#[from] DecodeTxError),
}

impl From<sqlx::Error> for IngestError {
    fn from(e: sqlx::Error) -> Self {
        Self::Store(e.into())
    }
}

/// Outcome of one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassStats {
    /// Transactions processed (including failed ones skipped).
    pub transactions: usize,
    /// New events stored.
    pub new_events: usize,
    /// Whether every listed signature was processed.
    pub complete: bool,
}

/// Slot up to which everything is indexed; read by the lag sampler.
#[derive(Debug, Default)]
pub struct Progress {
    synced_slot: AtomicU64,
}

impl Progress {
    /// Slot up to which every program transaction is indexed.
    pub fn synced_slot(&self) -> u64 {
        self.synced_slot.load(Ordering::Relaxed)
    }
}

/// Runs one ingestion pass.
pub async fn run_pass<S: ChainSource>(
    source: &S,
    pool: &PgPool,
    config: &IngestConfig,
    progress: &Progress,
) -> Result<PassStats, IngestError> {
    let program_id = config.program_id.to_string();
    // Read the head first: once every signature listed below is applied,
    // everything up to this slot is indexed.
    let head = source.slot().await?;
    metrics::gauge!(telemetry::HEAD_SLOT).set(head as f64);

    let cursor = store::load_cursor(pool, &program_id).await?;
    let sigs = source
        .signatures_after(cursor.as_ref().map(|(s, _)| s.as_str()), config.start_slot)
        .await?;
    let mut stats = PassStats::default();

    let mut fetched = stream::iter(sigs.iter().cloned())
        .map(|sig| async move {
            if sig.failed {
                Ok::<_, SourceError>((sig, None))
            } else {
                let tx = source.transaction(&sig.signature).await?;
                Ok((sig, Some(tx)))
            }
        })
        .buffered(config.fetch_concurrency.max(1));

    let mut current_slot: Option<(u64, tracing::Span)> = None;
    while let Some((sig, tx)) = fetched.try_next().await? {
        if current_slot.as_ref().is_none_or(|(s, _)| *s != sig.slot) {
            current_slot = Some((sig.slot, info_span!("slot", slot = sig.slot)));
        }
        let span = current_slot
            .as_ref()
            .map(|(_, s)| s.clone())
            .unwrap_or_else(tracing::Span::none);
        let started = Instant::now();
        let mut db = pool.begin().await?;
        let result = match tx {
            // Failed on chain: nothing to index, just move past it.
            None => {
                store::advance_cursor(&mut db, &program_id, &sig.signature, sig.slot).await?;
                "failed_tx"
            }
            Some(None) => {
                // Not yet served by the node: stop here and retry next pass.
                info!(signature = %sig.signature, "transaction not available yet; will retry");
                return Ok(stats);
            }
            Some(Some(raw)) => {
                let decoded = decode_tx(&raw, &config.program_id)?;
                let applied = store::apply_tx(&mut db, &program_id, &decoded)
                    .instrument(span.clone())
                    .await?;
                stats.new_events += applied.new_events;
                if decoded.events.is_empty() {
                    "no_events"
                } else if applied.new_events == 0 {
                    "duplicate"
                } else {
                    "indexed"
                }
            }
        };
        db.commit().await?;
        stats.transactions += 1;
        metrics::counter!(telemetry::TRANSACTIONS, "result" => result).increment(1);
        metrics::histogram!(telemetry::TX_APPLY_SECONDS).record(started.elapsed().as_secs_f64());
        span.in_scope(|| tracing::debug!(signature = %sig.signature, result, "processed"));
    }

    stats.complete = true;
    progress.synced_slot.fetch_max(head, Ordering::Relaxed);
    metrics::gauge!(telemetry::SYNCED_SLOT).set(progress.synced_slot() as f64);
    Ok(stats)
}

/// Runs passes until `shutdown` flips to `true`.
///
/// Transient errors are logged and retried with capped exponential backoff.
/// A decode error (data this build does not understand) is also retried,
/// but logged as an error: skipping it would silently lose data, so the
/// indexer stalls visibly (the lag metric grows) until it is upgraded.
pub async fn run<S: ChainSource>(
    source: Arc<S>,
    pool: PgPool,
    config: IngestConfig,
    progress: Arc<Progress>,
    wake: Arc<Notify>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backoff = config.poll_interval;
    loop {
        let wait = match run_pass(source.as_ref(), &pool, &config, &progress).await {
            Ok(stats) => {
                if stats.transactions > 0 {
                    info!(
                        transactions = stats.transactions,
                        events = stats.new_events,
                        "ingested"
                    );
                }
                backoff = config.poll_interval;
                config.poll_interval
            }
            Err(e) => {
                metrics::counter!(telemetry::INGEST_ERRORS).increment(1);
                match &e {
                    IngestError::Decode(_) => {
                        tracing::error!(error = %e, "cannot decode program data")
                    }
                    _ => warn!(error = %e, "ingestion pass failed"),
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
                backoff
            }
        };
        tokio::select! {
            () = wake.notified() => {}
            () = tokio::time::sleep(wait) => {}
            _ = shutdown.changed() => {}
        }
        if *shutdown.borrow() {
            info!("ingest loop stopped");
            return;
        }
    }
}

/// Publishes `current slot − synced slot` every second.
pub async fn sample_lag<S: ChainSource>(
    source: Arc<S>,
    progress: Arc<Progress>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = shutdown.changed() => return,
        }
        if let Ok(slot) = source.slot().await {
            let synced = progress.synced_slot();
            if synced > 0 {
                metrics::gauge!(telemetry::LAG_SLOTS).set(slot.saturating_sub(synced) as f64);
            }
        }
    }
}
