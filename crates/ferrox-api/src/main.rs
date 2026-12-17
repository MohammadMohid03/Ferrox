//! `ferrox-api` binary.

use std::net::SocketAddr;
use std::str::FromStr;

use anyhow::Context;
use clap::Parser;
use ferrox_api::config::Config;
use ferrox_api::state::AppState;
use ferrox_api::{app, telemetry};
use secrecy::ExposeSecret;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::sync::watch;
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::parse();
    telemetry::init_tracing(config.log_json);
    let metrics = telemetry::install_metrics().context("installing metrics recorder")?;

    let options = PgConnectOptions::from_str(config.database_url.expose_secret())
        .context("parsing DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect_with(options)
        .await
        .context("connecting to PostgreSQL")?;

    let state = AppState::new(pool.clone(), Some(metrics));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let feed = tokio::spawn(state.feed.clone().run(shutdown_rx));
    let router = app(state, &config.http)?;

    let listener = tokio::net::TcpListener::bind(config.bind)
        .await
        .with_context(|| format!("binding {}", config.bind))?;
    info!(addr = %config.bind, "api listening");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        // If installing the handler fails we simply never shut down
        // gracefully; the process can still be killed.
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .context("serving")?;

    info!("shutting down");
    // Receivers only stop listening at exit, so a send error is harmless.
    let _ = shutdown_tx.send(true);
    feed.await.context("feed task")?;
    pool.close().await;
    Ok(())
}
