//! `ferrox-bot` binary.
//!
//! ```text
//! ferrox-bot --config bot.toml mm --paper      # simulated quotes against live market data
//! ferrox-bot --config bot.toml mm --live       # real orders (devnet / localnet only)
//! ferrox-bot --config bot.toml arb            # paper arbitrage vs Jupiter (never trades)
//! ferrox-bot --config bot.toml deposit --base-account .. --quote-account .. --base 10 --quote 500
//! ```

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use ferrox_bot::api::FerroxApi;
use ferrox_bot::arb::{ArbSettings, Jupiter, PaperArb};
use ferrox_bot::config::{Config, ReferenceSource};
use ferrox_bot::exec::{ExecSettings, Executor};
use ferrox_bot::live::{self, LiveVenue, MarketInfo};
use ferrox_bot::mm::{MarketMaker, MmSettings, Venue};
use ferrox_bot::paper::{PaperBook, PaperVenue};
use ferrox_bot::price::{AnySource, FerroxMidSource, FixedSource, PythSource};
use ferrox_bot::risk::{KillSwitch, RiskLimits, RiskState};
use ferrox_bot::rpc::Rpc;
use ferrox_bot::strategy::QuoteParams;
use ferrox_bot::units::parse_decimal;
use ferrox_bot::{guard, telemetry};
use secrecy::{ExposeSecret, SecretBox};
use solana_keypair::Keypair;
use solana_signer::Signer;
use tracing::info;

#[derive(Parser)]
#[command(
    version,
    about = "Ferrox market maker and paper arbitrage (devnet / localnet / paper only)"
)]
struct Cli {
    /// Config file (TOML); `FERROX_BOT__*` variables override it.
    #[arg(long, short, env = "FERROX_BOT_CONFIG", default_value = "bot.toml")]
    config: PathBuf,
    /// Log as JSON lines.
    #[arg(long, env = "FERROX_LOG_JSON")]
    log_json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the market maker.
    Mm {
        /// Send real orders (devnet / localnet only).
        #[arg(long, conflicts_with = "paper", required_unless_present = "paper")]
        live: bool,
        /// Simulate quotes against live market data.
        #[arg(long)]
        paper: bool,
    },
    /// Scan for arbitrage against Jupiter and simulate PnL (never trades).
    Arb,
    /// Create the OpenOrders account if needed and deposit funds.
    Deposit {
        /// Source base token account.
        #[arg(long)]
        base_account: Pubkey,
        /// Source quote token account.
        #[arg(long)]
        quote_account: Pubkey,
        /// Base amount (base units, e.g. `1.5`).
        #[arg(long, default_value = "0")]
        base: String,
        /// Quote amount.
        #[arg(long, default_value = "0")]
        quote: String,
    },
}

/// Reads a Solana CLI keypair file (JSON array of 64 bytes).
fn read_keypair(path: &Path) -> anyhow::Result<Keypair> {
    let text = SecretBox::new(Box::new(
        std::fs::read_to_string(path)
            .with_context(|| format!("reading keypair {}", path.display()))?,
    ));
    let bytes = SecretBox::new(Box::new(
        serde_json::from_str::<Vec<u8>>(text.expose_secret())
            .context("keypair file is not a JSON byte array")?,
    ));
    Keypair::try_from(bytes.expose_secret().as_slice())
        .map_err(|_| anyhow::anyhow!("invalid keypair file"))
}

fn amount(s: &str, decimals: u8, what: &str) -> anyhow::Result<u128> {
    parse_decimal(s, u32::from(decimals)).with_context(|| format!("{what} = {s:?}"))
}

struct Ctx {
    config: Config,
    rpc: Arc<Rpc>,
    market: Pubkey,
    info: MarketInfo,
    api: FerroxApi,
    http: reqwest::Client,
}

async fn context(config: Config) -> anyhow::Result<Ctx> {
    let rpc = Arc::new(Rpc::new(config.cluster.rpc_url.expose_secret().to_string()));
    let market = Pubkey::from_str(&config.market.address).context("market.address")?;
    let info = live::load_market(rpc.as_ref(), market)
        .await
        .context("loading market")?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let api = FerroxApi::new(http.clone(), &config.market.api_url, &config.market.address);
    Ok(Ctx {
        config,
        rpc,
        market,
        info,
        api,
        http,
    })
}

async fn executor(ctx: &Ctx) -> anyhow::Result<Executor<Rpc>> {
    let cluster = guard::verify(ctx.rpc.as_ref()).await?;
    let path = ctx
        .config
        .cluster
        .keypair_path
        .as_deref()
        .context("cluster.keypair_path is required for live trading")?;
    let payer = Arc::new(read_keypair(path)?);
    info!(payer = %payer.pubkey(), ?cluster, "signer loaded");
    let exec = Executor::new(
        ctx.rpc.clone(),
        payer,
        ExecSettings::from(&ctx.config.execution),
        cluster,
    );
    #[cfg(feature = "jito")]
    let exec = match &ctx.config.execution.jito {
        Some(j) => exec.with_jito(ferrox_bot::exec::jito::JitoClient::new(
            ctx.http.clone(),
            j.url.clone(),
            Pubkey::from_str(&j.tip_account).context("execution.jito.tip_account")?,
            j.tip_lamports,
        )?),
        None => exec,
    };
    #[cfg(not(feature = "jito"))]
    if ctx.config.execution.jito.is_some() {
        bail!("execution.jito is set but this build lacks the `jito` feature");
    }
    Ok(exec)
}

fn reference(ctx: &Ctx) -> anyhow::Result<AnySource<Rpc>> {
    let r = &ctx.config.reference;
    let units = ctx.info.units;
    Ok(match r.source {
        ReferenceSource::Pyth => AnySource::Pyth(PythSource::new(
            Rpc::new(r.pyth_rpc_url.expose_secret().to_string()),
            Pubkey::from_str(&r.pyth_account).context("reference.pyth_account")?,
            units,
            r.max_staleness_secs,
            r.max_confidence_bps,
        )),
        ReferenceSource::Fixed => {
            let p = r.fixed_price.as_deref().context("reference.fixed_price")?;
            AnySource::Fixed(FixedSource(
                units.parse_price(p).context("reference.fixed_price")?,
            ))
        }
        ReferenceSource::FerroxMid => AnySource::FerroxMid(FerroxMidSource(ctx.api.clone())),
    })
}

fn mm_parts(ctx: &Ctx) -> anyhow::Result<(MmSettings, RiskState, KillSwitch)> {
    let c = &ctx.config;
    let qd = ctx.info.units.quote_decimals;
    let limits = RiskLimits {
        max_position_lots: c.risk.max_position_lots,
        max_order_notional: amount(&c.risk.max_order_notional, qd, "risk.max_order_notional")?,
        max_drawdown: amount(&c.risk.max_drawdown, qd, "risk.max_drawdown")?,
    };
    let s = &c.strategy;
    let settings = MmSettings {
        params: QuoteParams {
            half_spread_bps: s.half_spread_bps,
            levels: s.levels,
            level_spacing_bps: s.level_spacing_bps,
            size_lots: s.size_lots,
            target_inventory_lots: s.target_inventory_lots,
            max_skew_bps: s.max_skew_bps,
            max_position_lots: c.risk.max_position_lots,
        },
        requote_interval: Duration::from_millis(s.requote_interval_ms),
        requote_threshold_bps: s.requote_threshold_bps,
        tick: Duration::from_millis(s.tick_ms),
        market: ctx.info.params,
    };
    Ok((
        settings,
        RiskState::new(limits),
        KillSwitch::new(c.risk.kill_switch_file.clone()),
    ))
}

async fn run_mm<V: Venue>(ctx: &Ctx, venue: V) -> anyhow::Result<()> {
    let (settings, risk, kill) = mm_parts(ctx)?;
    let mut mm = MarketMaker::new(venue, reference(ctx)?, ctx.info.units, settings, risk, kill);
    mm.run(async {
        // If the handler cannot be installed the bot still stops via the
        // kill-switch file.
        let _ = tokio::signal::ctrl_c().await;
    })
    .await;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    telemetry::init_tracing(cli.log_json);
    let config =
        Config::load(&cli.config).with_context(|| format!("loading {}", cli.config.display()))?;
    telemetry::install_metrics(config.metrics.addr.parse().context("metrics.addr")?)?;
    let ctx = context(config).await?;
    let units = ctx.info.units;
    info!(market = %ctx.market, "market loaded");

    match cli.command {
        Command::Mm { live: true, .. } => {
            let exec = executor(&ctx).await?;
            let venue = LiveVenue::new(ctx.rpc.clone(), exec, ctx.info).await?;
            info!("market maker: LIVE (devnet / localnet)");
            run_mm(&ctx, venue).await
        }
        Command::Mm { .. } => {
            let p = &ctx.config.paper;
            let book = PaperBook::new(
                ctx.info.params,
                i128::try_from(amount(&p.base, units.base_decimals, "paper.base")?)?,
                i128::try_from(amount(&p.quote, units.quote_decimals, "paper.quote")?)?,
            );
            let venue = PaperVenue::new(ctx.api.clone(), book).await?;
            info!("market maker: PAPER (no transactions)");
            run_mm(&ctx, venue).await
        }
        Command::Arb => {
            let a = ctx
                .config
                .arb
                .clone()
                .context("the [arb] section is required for `arb`")?;
            let settings = ArbSettings {
                base_mint: a.base_mint,
                base_mint_decimals: a.base_mint_decimals,
                quote_mint: a.quote_mint,
                quote_mint_decimals: a.quote_mint_decimals,
                size_lots: a.size_lots,
                min_profit_bps: a.min_profit_bps,
                tx_cost: amount(&a.tx_cost, units.quote_decimals, "arb.tx_cost")?,
                slippage_bps: a.slippage_bps,
                interval: Duration::from_millis(a.interval_ms),
                log_file: a.log_file,
            };
            let jupiter = Jupiter::new(ctx.http.clone(), &a.jupiter_url, a.jupiter_api_key);
            let mut arb = PaperArb::new(ctx.api.clone(), jupiter, units, ctx.info.params, settings);
            info!("paper arbitrage: read-only, no transactions are ever sent");
            arb.run(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await;
            Ok(())
        }
        Command::Deposit {
            base_account,
            quote_account,
            base,
            quote,
        } => {
            let exec = executor(&ctx).await?;
            let base = u64::try_from(amount(&base, units.base_decimals, "--base")?)?;
            let quote = u64::try_from(amount(&quote, units.quote_decimals, "--quote")?)?;
            if base == 0 && quote == 0 {
                bail!("nothing to deposit");
            }
            live::deposit(
                ctx.rpc.as_ref(),
                &exec,
                &ctx.info,
                base_account,
                quote_account,
                base,
                quote,
            )
            .await?;
            Ok(())
        }
    }
}
