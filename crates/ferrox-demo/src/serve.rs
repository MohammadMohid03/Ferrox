//! `serve`: hosts the web UI for the localnet demo.
//!
//! - `/` and every unknown path: the built app in `web/dist` (single-page
//!   app, so unknown paths fall back to `index.html`);
//! - `GET /config.json`: endpoints, market and token symbols for the app;
//! - `POST /faucet {"owner": "<pubkey>"}`: airdrops SOL and mints the demo's
//!   test tokens to the owner's associated token accounts.
//!
//! Like `seed`, it refuses to start unless the RPC is a local validator, so
//! the faucet can never touch a public cluster.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anchor_lang::solana_program::pubkey::Pubkey;
use anyhow::{bail, Context};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ferrox_bot::guard::{self, Cluster};
use ferrox_bot::rpc::Rpc;
use serde::{Deserialize, Serialize};
use solana_commitment_config::CommitmentConfig;
use solana_keypair::Keypair;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_signer::Signer;
use tower_http::services::{ServeDir, ServeFile};

use crate::chain::{self, read_keypair, Chain};
use crate::seed::{DemoInfo, BASE_SYMBOL, QUOTE_SYMBOL};

/// SOL airdropped per faucet request (for transaction fees and rent).
const FAUCET_LAMPORTS: u64 = 5_000_000_000;
/// Base test tokens per request, in whole tokens.
const FAUCET_BASE: u64 = 100;
/// Quote test tokens per request, in whole tokens.
const FAUCET_QUOTE: u64 = 20_000;
/// Minimum time between two requests for the same wallet.
const FAUCET_COOLDOWN: Duration = Duration::from_secs(20);

/// Where the server listens and what it serves.
pub struct ServeArgs {
    /// `demo.json` written by `seed`.
    pub info: PathBuf,
    /// Listen address.
    pub bind: SocketAddr,
    /// Built web app (`web/dist`).
    pub web_dir: PathBuf,
    /// Ferrox API URL as seen from the browser.
    pub api: String,
}

struct AppState {
    chain: Chain,
    mint_authority: Keypair,
    base_mint: Pubkey,
    quote_mint: Pubkey,
    base_decimals: u8,
    quote_decimals: u8,
    config: WebConfig,
    last_request: Mutex<HashMap<Pubkey, Instant>>,
}

/// Runtime configuration read by the web app at startup.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebConfig {
    cluster: &'static str,
    rpc_url: String,
    api_url: String,
    program_id: String,
    market: String,
    base_symbol: &'static str,
    quote_symbol: &'static str,
    faucet: bool,
}

#[derive(Deserialize)]
struct FaucetRequest {
    owner: String,
}

#[derive(Serialize)]
struct FaucetResponse {
    sol: String,
    base: String,
    quote: String,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

type ApiError = (StatusCode, Json<ErrorBody>);

fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(ErrorBody {
            error: message.into(),
        }),
    )
}

/// Runs the web server until Ctrl-C.
pub async fn run(args: ServeArgs) -> anyhow::Result<()> {
    let info: DemoInfo = serde_json::from_slice(
        &std::fs::read(&args.info).with_context(|| format!("reading {}", args.info.display()))?,
    )?;
    let cluster = guard::verify(&Rpc::new(info.rpc_url.clone()))
        .await?
        .cluster();
    if cluster != Cluster::Local {
        bail!("the demo web server only runs against a local validator (found {cluster:?})");
    }
    if !args.web_dir.join("index.html").is_file() {
        bail!(
            "{} has no index.html: build the app first (cd web && npm ci && npm run build)",
            args.web_dir.display()
        );
    }

    let rpc = RpcClient::new_with_commitment(info.rpc_url.clone(), CommitmentConfig::confirmed());
    let base_mint = Pubkey::from_str(&info.base_mint).context("base mint")?;
    let quote_mint = Pubkey::from_str(&info.quote_mint).context("quote mint")?;
    let base_decimals = chain::mint_decimals(&rpc, &base_mint).await?;
    let quote_decimals = chain::mint_decimals(&rpc, &quote_mint).await?;
    let state = Arc::new(AppState {
        chain: Chain {
            rpc,
            payer: read_keypair(&info.payer_keypair)?,
        },
        mint_authority: read_keypair(&info.mint_authority_keypair)?,
        base_mint,
        quote_mint,
        base_decimals,
        quote_decimals,
        config: WebConfig {
            cluster: "localnet",
            rpc_url: info.rpc_url.clone(),
            api_url: args.api.trim_end_matches('/').to_string(),
            program_id: ferrox_client::PROGRAM_ID.to_string(),
            market: info.market.clone(),
            base_symbol: BASE_SYMBOL,
            quote_symbol: QUOTE_SYMBOL,
            faucet: true,
        },
        last_request: Mutex::new(HashMap::new()),
    });

    let app = router(state, &args.web_dir);
    let listener = tokio::net::TcpListener::bind(args.bind)
        .await
        .with_context(|| format!("binding {}", args.bind))?;
    println!("Ferrox web UI on http://{}", args.bind);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn router(state: Arc<AppState>, web_dir: &Path) -> Router {
    let spa = ServeDir::new(web_dir).fallback(ServeFile::new(web_dir.join("index.html")));
    Router::new()
        .route("/config.json", get(config))
        .route("/faucet", post(faucet))
        .fallback_service(spa)
        .with_state(state)
}

async fn config(State(state): State<Arc<AppState>>) -> Json<WebConfig> {
    Json(state.config.clone())
}

async fn faucet(
    State(state): State<Arc<AppState>>,
    Json(req): Json<FaucetRequest>,
) -> Result<Json<FaucetResponse>, ApiError> {
    let owner = Pubkey::from_str(req.owner.trim())
        .map_err(|_| error(StatusCode::BAD_REQUEST, "owner is not a valid public key"))?;
    {
        let mut last = state
            .last_request
            .lock()
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "faucet state poisoned"))?;
        let now = Instant::now();
        if let Some(at) = last.get(&owner) {
            let wait = FAUCET_COOLDOWN.saturating_sub(now.duration_since(*at));
            if !wait.is_zero() {
                return Err(error(
                    StatusCode::TOO_MANY_REQUESTS,
                    format!("try again in {}s", wait.as_secs().max(1)),
                ));
            }
        }
        last.insert(owner, now);
    }

    let result = fund(&state, &owner).await;
    match result {
        Ok(()) => {
            println!("faucet: funded {owner}");
            Ok(Json(FaucetResponse {
                sol: (FAUCET_LAMPORTS / 1_000_000_000).to_string(),
                base: FAUCET_BASE.to_string(),
                quote: FAUCET_QUOTE.to_string(),
            }))
        }
        Err(e) => {
            // Let the wallet retry at once after a failure.
            if let Ok(mut last) = state.last_request.lock() {
                last.remove(&owner);
            }
            eprintln!("faucet: {owner}: {e:#}");
            Err(error(StatusCode::BAD_GATEWAY, "faucet transaction failed"))
        }
    }
}

async fn fund(state: &AppState, owner: &Pubkey) -> anyhow::Result<()> {
    state.chain.airdrop(owner, FAUCET_LAMPORTS).await?;
    let base_amount = FAUCET_BASE
        .checked_mul(10u64.pow(u32::from(state.base_decimals)))
        .context("base amount overflow")?;
    let quote_amount = FAUCET_QUOTE
        .checked_mul(10u64.pow(u32::from(state.quote_decimals)))
        .context("quote amount overflow")?;
    let payer = state.chain.payer.pubkey();
    let authority = state.mint_authority.pubkey();
    let mut ixs = Vec::with_capacity(4);
    for (mint, amount) in [
        (state.base_mint, base_amount),
        (state.quote_mint, quote_amount),
    ] {
        let ata = chain::associated_token_address(owner, &mint)?;
        ixs.push(chain::create_ata_idempotent(&payer, &ata, owner, &mint)?);
        ixs.push(chain::mint_to(&mint, &ata, &authority, amount)?);
    }
    state.chain.send(&ixs, &[&state.mint_authority]).await
}
