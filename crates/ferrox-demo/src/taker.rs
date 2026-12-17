//! `taker`: random immediate-or-cancel orders that cross the bot's quotes.

use std::path::Path;
use std::time::Duration;

use anchor_lang::solana_program::pubkey::Pubkey;
use anyhow::Context;
use ferrox_bot::live;
use ferrox_bot::rpc::Rpc;
use ferrox_client::{self as client, OrderTypeArg, PlaceOrderArgs, SelfTradeArg, SideArg};
use solana_commitment_config::CommitmentConfig;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_signer::Signer;

use crate::chain::{read_keypair, Chain};
use crate::seed::DemoInfo;

/// xorshift64*: enough randomness for order flow, no extra dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

/// Sends a random IOC order every `interval` until Ctrl-C.
pub async fn run(info_path: &Path, interval: Duration) -> anyhow::Result<()> {
    let info: DemoInfo = serde_json::from_str(&std::fs::read_to_string(info_path)?)?;
    let market: Pubkey = info.market.parse().context("market")?;
    let taker = read_keypair(&info.taker_keypair)?;
    let rpc = Rpc::new(info.rpc_url.clone());
    let info_m = live::load_market(&rpc, market).await?;
    let (keys, units) = (info_m.keys, info_m.units);
    let reference = units
        .parse_price(&info.reference_price)?
        .floor()
        .context("reference price")?
        .get();
    let chain = Chain {
        rpc: RpcClient::new_with_commitment(info.rpc_url.clone(), CommitmentConfig::confirmed()),
        payer: taker,
    };
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos() as u64;
    let mut rng = Rng(seed | 1);
    let mut n: u64 = 0;
    let mut tick = tokio::time::interval(interval);
    // One future for the whole run: a signal that arrives while a
    // transaction is in flight must not be lost.
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = &mut ctrl_c => return Ok(()),
        }
        n += 1;
        let buy = rng.next().is_multiple_of(2);
        let lots = rng.range(5, 40);
        // ±0.5% around the reference: through every level of the bot's ladder.
        let limit = if buy {
            reference + reference / 200
        } else {
            reference - reference / 200
        };
        let args = PlaceOrderArgs {
            side: if buy { SideArg::Bid } else { SideArg::Ask },
            limit_price: limit,
            max_base_lots: lots,
            order_type: OrderTypeArg::ImmediateOrCancel,
            self_trade: SelfTradeArg::CancelTaking,
            client_order_id: n,
            max_fills: 8,
        };
        let ix = client::place_order(&keys, &chain.payer.pubkey(), args);
        if let Err(e) = chain.send(&[ix], &[]).await {
            eprintln!("taker order failed: {e}");
        }
    }
}
