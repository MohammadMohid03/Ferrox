//! `seed`: a SOL/USDC-like market on localnet with a funded bot and taker.
//!
//! Writes into the output directory:
//! - `bot.json`, `taker.json`: keypairs (localnet only, generated here);
//! - `bot.toml`: a `ferrox-bot` config for `mm --live` on this market;
//! - `demo.json`: addresses the taker and watcher need.

use std::path::{Path, PathBuf};

use anchor_lang::solana_program::pubkey::Pubkey;
use anyhow::{bail, Context};
use ferrox_bot::guard::{self, Cluster};
use ferrox_bot::rpc::Rpc;
use ferrox_client::{self as client, InitializeMarketArgs, MarketKeys};
use serde::{Deserialize, Serialize};
use solana_commitment_config::CommitmentConfig;
use solana_keypair::Keypair;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_signer::Signer;

use crate::chain::{write_keypair, Chain, TOKEN};

/// 1 lot = 0.001 base (base has 9 decimals).
pub const BASE_LOT_SIZE: u64 = 1_000_000;
/// 1 tick = 10 quote atoms per lot = 0.01 quote per base (quote has 6 decimals).
pub const QUOTE_TICK_SIZE: u64 = 10;
/// Reference price used by the demo bot.
pub const REFERENCE_PRICE: &str = "150";

/// Display symbols of the demo's test tokens. The `t` prefix marks them as
/// localnet test tokens, not the real assets.
pub const BASE_SYMBOL: &str = "tSOL";
/// Quote token symbol.
pub const QUOTE_SYMBOL: &str = "tUSDC";

/// What the taker, watcher and web server need.
#[derive(Debug, Serialize, Deserialize)]
pub struct DemoInfo {
    /// RPC URL.
    pub rpc_url: String,
    /// Market address.
    pub market: String,
    /// Base mint.
    pub base_mint: String,
    /// Quote mint.
    pub quote_mint: String,
    /// Fee payer keypair file (funds the faucet).
    pub payer_keypair: PathBuf,
    /// Mint authority keypair file of both test mints (faucet).
    pub mint_authority_keypair: PathBuf,
    /// Bot wallet.
    pub bot: String,
    /// Taker keypair file.
    pub taker_keypair: PathBuf,
    /// Reference price (quote per base).
    pub reference_price: String,
}

/// Seeds the market and writes the demo files to `out`.
pub async fn seed(rpc_url: &str, api_url: &str, out: &Path) -> anyhow::Result<()> {
    let cluster = guard::verify(&Rpc::new(rpc_url.to_string()))
        .await?
        .cluster();
    if cluster != Cluster::Local {
        bail!("the demo only runs on a local validator (found {cluster:?})");
    }
    std::fs::create_dir_all(out)?;

    let chain = Chain {
        rpc: RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed()),
        payer: Keypair::new(),
    };
    chain
        .airdrop(&chain.payer.pubkey(), 100_000_000_000)
        .await?;
    println!("payer funded");

    let mint_authority = Keypair::new();
    let base_mint = chain.mint(&mint_authority.pubkey(), 9).await?;
    let quote_mint = chain.mint(&mint_authority.pubkey(), 6).await?;

    let authority = Keypair::new();
    let books = [Keypair::new(), Keypair::new(), Keypair::new()];
    let mut ixs = Vec::new();
    for (kp, size) in books.iter().zip([
        client::book_side_space(),
        client::book_side_space(),
        client::event_queue_space(),
    ]) {
        ixs.push(client::create_program_account(
            &chain.payer.pubkey(),
            &kp.pubkey(),
            chain.rent(size).await?,
            size,
        ));
    }
    let keys = MarketKeys::derive(
        authority.pubkey(),
        base_mint,
        quote_mint,
        TOKEN,
        TOKEN,
        books[0].pubkey(),
        books[1].pubkey(),
        books[2].pubkey(),
    );
    let args = InitializeMarketArgs {
        base_lot_size: BASE_LOT_SIZE,
        quote_tick_size: QUOTE_TICK_SIZE,
        taker_fee_bps: 20,
        maker_fee_bps: 5,
    };
    ixs.push(client::initialize_market(
        &keys,
        &chain.payer.pubkey(),
        args,
    ));
    chain
        .send(&ixs, &[&authority, &books[0], &books[1], &books[2]])
        .await
        .context("initialize_market")?;
    println!("market {}", keys.market);

    // Bot: 50 base + 10,000 quote. Taker: 100 base + 20,000 quote.
    let bot = Keypair::new();
    let taker = Keypair::new();
    for (kp, base, quote) in [
        (&bot, 50_000_000_000u64, 10_000_000_000u64),
        (&taker, 100_000_000_000, 20_000_000_000),
    ] {
        chain.airdrop(&kp.pubkey(), 10_000_000_000).await?;
        let base_acct = chain
            .token_account(&base_mint, &kp.pubkey(), &mint_authority, base)
            .await?;
        let quote_acct = chain
            .token_account(&quote_mint, &kp.pubkey(), &mint_authority, quote)
            .await?;
        chain
            .send(
                &[
                    client::create_open_orders(&keys, &chain.payer.pubkey(), &kp.pubkey()),
                    client::deposit(&keys, &kp.pubkey(), &base_acct, &quote_acct, base, quote),
                ],
                &[kp],
            )
            .await
            .context("deposit")?;
    }
    println!("bot {} and taker {} funded", bot.pubkey(), taker.pubkey());

    let out = std::fs::canonicalize(out)?;
    write_keypair(&bot, &out.join("bot.json"))?;
    write_keypair(&taker, &out.join("taker.json"))?;
    write_keypair(&chain.payer, &out.join("payer.json"))?;
    write_keypair(&mint_authority, &out.join("mint_authority.json"))?;
    std::fs::write(
        out.join("bot.toml"),
        bot_config(rpc_url, api_url, &keys.market, &out.join("bot.json")),
    )?;
    let info = DemoInfo {
        rpc_url: rpc_url.to_string(),
        market: keys.market.to_string(),
        base_mint: base_mint.to_string(),
        quote_mint: quote_mint.to_string(),
        payer_keypair: out.join("payer.json"),
        mint_authority_keypair: out.join("mint_authority.json"),
        bot: bot.pubkey().to_string(),
        taker_keypair: out.join("taker.json"),
        reference_price: REFERENCE_PRICE.to_string(),
    };
    std::fs::write(out.join("demo.json"), serde_json::to_string_pretty(&info)?)?;
    println!("wrote {}", out.display());
    Ok(())
}

fn bot_config(rpc_url: &str, api_url: &str, market: &Pubkey, keypair: &Path) -> String {
    format!(
        r#"# Generated by `ferrox-demo seed` (localnet only).
[cluster]
rpc_url = "{rpc_url}"
keypair_path = "{keypair}"

[market]
address = "{market}"
api_url = "{api_url}"

[reference]
# Fixed: the devnet Pyth account is often minutes old, and a localnet market
# has no external price. Inventory skew still moves the quotes.
source = "fixed"
fixed_price = "{REFERENCE_PRICE}"

[strategy]
half_spread_bps = 10
levels = 3
level_spacing_bps = 10
size_lots = 30
target_inventory_lots = 0
max_skew_bps = 50
requote_interval_ms = 5000
requote_threshold_bps = 5
tick_ms = 500

[risk]
max_position_lots = 600
max_order_notional = "100"
max_drawdown = "50"

[execution]
resend_interval_ms = 400

[metrics]
addr = "127.0.0.1:9200"
"#,
        keypair = keypair.display()
    )
}
