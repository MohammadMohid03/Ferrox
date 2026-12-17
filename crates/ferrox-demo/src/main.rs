//! `ferrox-demo`: localnet demo driver used by `scripts/demo.sh`.
//!
//! ```text
//! ferrox-demo seed  --out demo          # market + funded bot and taker, writes demo/bot.toml
//! ferrox-demo taker --info demo/demo.json
//! ferrox-demo watch --info demo/demo.json
//! ```
//!
//! `seed` refuses anything but a local validator (genesis-hash check).

mod chain;
mod seed;
mod taker;
mod watch;

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Ferrox localnet demo")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a market with a funded bot and taker; write configs and keys.
    Seed {
        /// Local validator RPC.
        #[arg(long, default_value = "http://127.0.0.1:8899")]
        rpc: String,
        /// Ferrox API (written into the bot config).
        #[arg(long, default_value = "http://127.0.0.1:8080")]
        api: String,
        /// Output directory.
        #[arg(long, default_value = "demo")]
        out: PathBuf,
    },
    /// Send random immediate-or-cancel orders against the bot.
    Taker {
        /// `demo.json` written by `seed`.
        #[arg(long, default_value = "demo/demo.json")]
        info: PathBuf,
        /// Milliseconds between orders.
        #[arg(long, default_value = "1200")]
        interval_ms: u64,
    },
    /// Print live trades and the bot's inventory and PnL.
    Watch {
        /// `demo.json` written by `seed`.
        #[arg(long, default_value = "demo/demo.json")]
        info: PathBuf,
        /// Ferrox API.
        #[arg(long, default_value = "http://127.0.0.1:8080")]
        api: String,
        /// Bot metrics endpoint.
        #[arg(long, default_value = "http://127.0.0.1:9200/metrics")]
        metrics: String,
        /// Stop after this many seconds (default: until Ctrl-C).
        #[arg(long)]
        seconds: Option<u64>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Seed { rpc, api, out } => seed::seed(&rpc, &api, &out).await,
        Command::Taker { info, interval_ms } => {
            taker::run(&info, Duration::from_millis(interval_ms)).await
        }
        Command::Watch {
            info,
            api,
            metrics,
            seconds,
        } => watch::run(&info, &api, &metrics, seconds.map(Duration::from_secs)).await,
    }
}
