//! `ferrox-indexer` binary.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use ferrox_indexer::config::Config;
use ferrox_indexer::ingest::{self, IngestConfig, Progress};
use ferrox_indexer::source::{watch_program_logs, RpcSource};
use ferrox_indexer::{reconcile, store, telemetry, MIGRATOR};
use secrecy::ExposeSecret;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::sync::{watch, Notify};
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::parse();
    telemetry::init_tracing(config.log_json);
    telemetry::install_metrics(config.metrics_addr).context("starting metrics exporter")?;

    let options = PgConnectOptions::from_str(config.database_url.expose_secret())
        .context("parsing DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
        .context("connecting to PostgreSQL")?;
    MIGRATOR.run(&pool).await.context("running migrations")?;

    let commitment = config.commitment.into();
    let source = Arc::new(RpcSource::new(
        config.rpc_url.clone(),
        config.program_id,
        commitment,
    ));
    let progress = Arc::new(Progress::default());
    let wake = Arc::new(Notify::new());
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    info!(program = %config.program_id, rpc = %config.rpc_url, commitment = ?config.commitment, "indexer starting");

    tokio::spawn(watch_program_logs(
        config.ws_url.clone(),
        config.program_id,
        commitment,
        wake.clone(),
    ));
    tokio::spawn(ingest::sample_lag(
        source.clone(),
        progress.clone(),
        shutdown_rx.clone(),
    ));
    if config.reconcile_secs > 0 {
        tokio::spawn(reconcile::run(
            source.clone(),
            pool.clone(),
            Duration::from_secs(config.reconcile_secs),
            shutdown_rx.clone(),
        ));
    }
    tokio::spawn(prune(
        pool.clone(),
        config.book_update_retention_hours,
        shutdown_rx.clone(),
    ));

    let ingest = tokio::spawn(ingest::run(
        source,
        pool.clone(),
        IngestConfig {
            program_id: config.program_id,
            start_slot: config.start_slot,
            poll_interval: Duration::from_millis(config.poll_interval_ms),
            fetch_concurrency: config.fetch_concurrency,
        },
        progress,
        wake,
        shutdown_rx,
    ));

    tokio::signal::ctrl_c()
        .await
        .context("waiting for ctrl-c")?;
    info!("shutting down");
    // Receivers only stop listening at exit, so a send error is harmless.
    let _ = shutdown_tx.send(true);
    // The ingest loop finishes its current database transaction first.
    ingest.await.context("ingest task")?;
    pool.close().await;
    Ok(())
}

async fn prune(pool: sqlx::PgPool, hours: i32, mut shutdown: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(600));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = shutdown.changed() => return,
        }
        match store::prune_book_updates(&pool, hours).await {
            Ok(0) => {}
            Ok(n) => info!(rows = n, "pruned book updates"),
            Err(e) => tracing::warn!(error = %e, "pruning book updates failed"),
        }
    }
}
