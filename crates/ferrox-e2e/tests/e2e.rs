//! End-to-end: a real validator running the program, the indexer and the
//! API (docker-compose). Orders go in through the SDK over JSON-RPC; the
//! test then waits for the REST API to reflect them.
//!
//! Localnet only: every key is generated here and funded by airdrop.
//!
//! ```text
//! scripts/e2e.sh        # compose up, run this test, compose down
//! ```
//!
//! Endpoints: `FERROX_E2E_RPC_URL` (default `http://127.0.0.1:8899`) and
//! `FERROX_E2E_API_URL` (default `http://127.0.0.1:8080`).

#![allow(clippy::result_large_err)]

use std::time::{Duration, Instant};

use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program_pack::Pack;
use anchor_lang::solana_program::pubkey::Pubkey;
use anchor_spl::token_2022::spl_token_2022;
use ferrox_client::{
    self as client, InitializeMarketArgs, MarketKeys, OrderTypeArg, PlaceOrderArgs, SelfTradeArg,
    SideArg,
};
use serde_json::Value;
use solana_commitment_config::CommitmentConfig;
use solana_keypair::Keypair;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_signer::Signer;
use solana_transaction::Transaction;

const TOKEN: Pubkey = anchor_spl::token::ID;
const TIMEOUT: Duration = Duration::from_secs(60);

struct Chain {
    rpc: RpcClient,
    payer: Keypair,
}

impl Chain {
    async fn send(&self, ixs: &[Instruction], extra: &[&Keypair]) {
        let blockhash = self.rpc.get_latest_blockhash().await.expect("blockhash");
        let mut signers: Vec<&Keypair> = vec![&self.payer];
        signers.extend_from_slice(extra);
        let tx = Transaction::new_signed_with_payer(
            ixs,
            Some(&self.payer.pubkey()),
            &signers,
            blockhash,
        );
        self.rpc
            .send_and_confirm_transaction(&tx)
            .await
            .expect("transaction");
    }

    async fn rent(&self, space: usize) -> u64 {
        self.rpc
            .get_minimum_balance_for_rent_exemption(space)
            .await
            .expect("rent")
    }

    async fn airdrop(&self, to: &Pubkey, lamports: u64) {
        let sig = self
            .rpc
            .request_airdrop(to, lamports)
            .await
            .expect("airdrop");
        let started = Instant::now();
        while !self.rpc.confirm_transaction(&sig).await.expect("confirm") {
            assert!(started.elapsed() < TIMEOUT, "airdrop not confirmed");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn mint(&self, authority: &Pubkey, decimals: u8) -> Pubkey {
        let mint = Keypair::new();
        let space = spl_token_2022::state::Mint::LEN;
        let ixs = [
            system_create(
                &self.payer.pubkey(),
                &mint.pubkey(),
                self.rent(space).await,
                space,
                &TOKEN,
            ),
            spl_token_2022::instruction::initialize_mint2(
                &TOKEN,
                &mint.pubkey(),
                authority,
                None,
                decimals,
            )
            .expect("ix"),
        ];
        self.send(&ixs, &[&mint]).await;
        mint.pubkey()
    }

    async fn token_account(
        &self,
        mint: &Pubkey,
        owner: &Pubkey,
        mint_authority: &Keypair,
        amount: u64,
    ) -> Pubkey {
        let acct = Keypair::new();
        let space = spl_token_2022::state::Account::LEN;
        let ixs = [
            system_create(
                &self.payer.pubkey(),
                &acct.pubkey(),
                self.rent(space).await,
                space,
                &TOKEN,
            ),
            spl_token_2022::instruction::initialize_account3(&TOKEN, &acct.pubkey(), mint, owner)
                .expect("ix"),
            spl_token_2022::instruction::mint_to(
                &TOKEN,
                mint,
                &acct.pubkey(),
                &mint_authority.pubkey(),
                &[],
                amount,
            )
            .expect("ix"),
        ];
        self.send(&ixs, &[&acct, mint_authority]).await;
        acct.pubkey()
    }
}

/// `system_program::create_account`, encoded by hand.
fn system_create(
    payer: &Pubkey,
    account: &Pubkey,
    lamports: u64,
    space: usize,
    owner: &Pubkey,
) -> Instruction {
    use anchor_lang::solana_program::instruction::AccountMeta;
    let mut data = Vec::with_capacity(52);
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&(space as u64).to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: anchor_lang::system_program::ID,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*account, true),
        ],
        data,
    }
}

fn order(
    side: SideArg,
    price: u64,
    lots: u64,
    order_type: OrderTypeArg,
    client_order_id: u64,
) -> PlaceOrderArgs {
    PlaceOrderArgs {
        side,
        limit_price: price,
        max_base_lots: lots,
        order_type,
        self_trade: SelfTradeArg::CancelResting,
        client_order_id,
        max_fills: 16,
    }
}

/// Polls `path` until `check` accepts the JSON body.
async fn wait_for(
    http: &reqwest::Client,
    api: &str,
    path: &str,
    check: impl Fn(&Value) -> bool,
) -> Value {
    let started = Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < TIMEOUT {
        if let Ok(res) = http.get(format!("{api}{path}")).send().await {
            if let Ok(body) = res.json::<Value>().await {
                if check(&body) {
                    return body;
                }
                last = body;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("timed out waiting for {path}; last response: {last}");
}

/// Connects to the validator and funds a fresh payer; returns the RPC URL too.
async fn connect() -> (Chain, String) {
    let rpc_url =
        std::env::var("FERROX_E2E_RPC_URL").unwrap_or_else(|_| "http://127.0.0.1:8899".into());
    let chain = Chain {
        rpc: RpcClient::new_with_commitment(rpc_url.clone(), CommitmentConfig::confirmed()),
        payer: Keypair::new(),
    };
    chain.airdrop(&chain.payer.pubkey(), 100_000_000_000).await;
    (chain, rpc_url)
}

/// A fresh market with its mints.
struct TestMarket {
    keys: MarketKeys,
    mint_authority: Keypair,
    base_mint: Pubkey,
    quote_mint: Pubkey,
}

/// Market: 1 lot = 0.001 base, 1 tick = 0.001 quote per base; fees 20/5 bps.
async fn setup_market(chain: &Chain) -> TestMarket {
    let mint_authority = Keypair::new();
    let base_mint = chain.mint(&mint_authority.pubkey(), 9).await;
    let quote_mint = chain.mint(&mint_authority.pubkey(), 6).await;
    let authority = Keypair::new();
    let books = [Keypair::new(), Keypair::new(), Keypair::new()];
    let sizes = [
        client::book_side_space(),
        client::book_side_space(),
        client::event_queue_space(),
    ];
    let mut ixs = Vec::new();
    for (kp, size) in books.iter().zip(sizes) {
        ixs.push(client::create_program_account(
            &chain.payer.pubkey(),
            &kp.pubkey(),
            chain.rent(size).await,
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
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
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
        .await;
    TestMarket {
        keys,
        mint_authority,
        base_mint,
        quote_mint,
    }
}

#[tokio::test]
#[ignore = "needs the docker-compose stack: run scripts/e2e.sh"]
async fn api_reflects_orders_placed_through_the_sdk() {
    let (chain, _) = connect().await;
    let api =
        std::env::var("FERROX_E2E_API_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());

    let TestMarket {
        keys,
        mint_authority,
        base_mint,
        quote_mint,
    } = setup_market(&chain).await;

    // Two funded traders with open-orders accounts.
    let mut traders = Vec::new();
    for _ in 0..2 {
        let kp = Keypair::new();
        let base = chain
            .token_account(&base_mint, &kp.pubkey(), &mint_authority, 100_000_000_000)
            .await;
        let quote = chain
            .token_account(&quote_mint, &kp.pubkey(), &mint_authority, 1_000_000_000)
            .await;
        chain
            .send(
                &[
                    client::create_open_orders(&keys, &chain.payer.pubkey(), &kp.pubkey()),
                    client::deposit(
                        &keys,
                        &kp.pubkey(),
                        &base,
                        &quote,
                        50_000_000_000,
                        500_000_000,
                    ),
                ],
                &[&kp],
            )
            .await;
        traders.push(kp);
    }
    let (maker, taker) = (&traders[0], &traders[1]);

    // Maker: asks at 1.500 (10 lots) and 1.510 (10 lots), a bid at 1.490.
    chain
        .send(
            &[
                client::place_order(
                    &keys,
                    &maker.pubkey(),
                    order(SideArg::Ask, 1_500, 10, OrderTypeArg::Limit, 1),
                ),
                client::place_order(
                    &keys,
                    &maker.pubkey(),
                    order(SideArg::Ask, 1_510, 10, OrderTypeArg::Limit, 2),
                ),
                client::place_order(
                    &keys,
                    &maker.pubkey(),
                    order(SideArg::Bid, 1_490, 20, OrderTypeArg::Limit, 3),
                ),
            ],
            &[maker],
        )
        .await;
    // Taker: IOC buy of 4 lots up to 1.500.
    chain
        .send(
            &[client::place_order(
                &keys,
                &taker.pubkey(),
                order(SideArg::Bid, 1_500, 4, OrderTypeArg::ImmediateOrCancel, 9),
            )],
            &[taker],
        )
        .await;

    let http = reqwest::Client::new();
    let market = keys.market.to_string();

    let m = wait_for(&http, &api, &format!("/markets/{market}"), |b| {
        b["address"] == market.as_str()
    })
    .await;
    assert_eq!(m["min_size"], "0.001");
    assert_eq!(m["tick_price"], "0.001");

    let book = wait_for(&http, &api, &format!("/markets/{market}/orderbook"), |b| {
        b["asks"].as_array().is_some_and(|a| a.len() == 2) && b["asks"][0]["lots"] == "6"
    })
    .await;
    assert_eq!(book["asks"][0]["price"], "1.5");
    assert_eq!(book["asks"][1]["price"], "1.51");
    assert_eq!(book["asks"][1]["lots"], "10");
    assert_eq!(book["bids"][0]["price"], "1.49");
    assert_eq!(book["bids"][0]["size"], "0.02");

    let trades = wait_for(&http, &api, &format!("/markets/{market}/trades"), |b| {
        b["data"].as_array().is_some_and(|d| !d.is_empty())
    })
    .await;
    let t = &trades["data"][0];
    assert_eq!(t["side"], "buy");
    assert_eq!(t["price"], "1.5");
    assert_eq!(t["size"], "0.004");
    assert_eq!(t["taker"], taker.pubkey().to_string());
    assert_eq!(t["maker"], maker.pubkey().to_string());

    let orders = wait_for(
        &http,
        &api,
        &format!("/users/{}/orders?market={market}", maker.pubkey()),
        |b| b["data"].as_array().is_some_and(|d| d.len() == 3),
    )
    .await;
    let first_ask = orders["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["client_order_id"] == "1")
        .unwrap();
    assert_eq!(first_ask["status"], "open");
    assert_eq!(first_ask["filled"], "0.004");
    assert_eq!(first_ask["remaining"], "0.006");

    let candles = wait_for(
        &http,
        &api,
        &format!("/markets/{market}/candles?resolution=1m"),
        |b| b.as_array().is_some_and(|c| !c.is_empty()),
    )
    .await;
    assert_eq!(candles[0]["trades"], 1);

    // Cancel everything and watch the book empty.
    chain
        .send(&[client::cancel_all(&keys, &maker.pubkey(), 16)], &[maker])
        .await;
    let book = wait_for(&http, &api, &format!("/markets/{market}/orderbook"), |b| {
        b["asks"].as_array().is_some_and(Vec::is_empty)
            && b["bids"].as_array().is_some_and(Vec::is_empty)
    })
    .await;
    assert!(book["seq"].as_i64().unwrap() > 0);
}

/// The market maker against the real program: quotes, holds, re-quotes
/// atomically with a skew after a taker fill (settled by its own crank),
/// and pulls everything on the kill switch.
#[tokio::test]
#[ignore = "needs the docker-compose stack: run scripts/e2e.sh"]
async fn market_maker_requotes_and_skews_after_a_fill() {
    use ferrox_bot::config::ExecutionConfig;
    use ferrox_bot::exec::{ExecSettings, Executor};
    use ferrox_bot::live::{self, LiveVenue};
    use ferrox_bot::mm::{MarketMaker, MmSettings, TickOutcome, Venue};
    use ferrox_bot::price::FixedSource;
    use ferrox_bot::risk::{KillSwitch, RiskLimits, RiskState};
    use ferrox_bot::rpc::Rpc;
    use ferrox_bot::strategy::QuoteParams;
    use ferrox_core::units::Side;
    use std::sync::Arc;

    let (chain, rpc_url) = connect().await;
    let m = setup_market(&chain).await;

    // The bot: its own SOL, token accounts, and a deposit made by the bot.
    let bot = Arc::new(Keypair::new());
    chain.airdrop(&bot.pubkey(), 10_000_000_000).await;
    let bot_base = chain
        .token_account(
            &m.base_mint,
            &bot.pubkey(),
            &m.mint_authority,
            50_000_000_000,
        )
        .await;
    let bot_quote = chain
        .token_account(&m.quote_mint, &bot.pubkey(), &m.mint_authority, 500_000_000)
        .await;
    let rpc = Arc::new(Rpc::new(rpc_url));
    let cluster = ferrox_bot::guard::verify(rpc.as_ref())
        .await
        .expect("local cluster");
    let info = live::load_market(rpc.as_ref(), m.keys.market)
        .await
        .expect("market");
    let exec_config = ExecutionConfig {
        resend_interval_ms: 300,
        ..ExecutionConfig::default()
    };
    let exec = Executor::new(
        rpc.clone(),
        bot.clone(),
        ExecSettings::from(&exec_config),
        cluster,
    );
    live::deposit(
        rpc.as_ref(),
        &exec,
        &info,
        bot_base,
        bot_quote,
        20_000_000_000,
        200_000_000,
    )
    .await
    .expect("deposit");

    // A taker with funds.
    let taker = Keypair::new();
    let taker_base = chain
        .token_account(
            &m.base_mint,
            &taker.pubkey(),
            &m.mint_authority,
            10_000_000_000,
        )
        .await;
    let taker_quote = chain
        .token_account(
            &m.quote_mint,
            &taker.pubkey(),
            &m.mint_authority,
            100_000_000,
        )
        .await;
    chain
        .send(
            &[
                client::create_open_orders(&m.keys, &chain.payer.pubkey(), &taker.pubkey()),
                client::deposit(
                    &m.keys,
                    &taker.pubkey(),
                    &taker_base,
                    &taker_quote,
                    10_000_000_000,
                    100_000_000,
                ),
            ],
            &[&taker],
        )
        .await;

    let venue = LiveVenue::new(rpc.clone(), exec, info)
        .await
        .expect("venue");
    let settings = MmSettings {
        params: QuoteParams {
            half_spread_bps: 100,
            levels: 1,
            level_spacing_bps: 10,
            size_lots: 10,
            target_inventory_lots: 0,
            max_skew_bps: 400,
            max_position_lots: 40,
        },
        requote_interval: Duration::from_secs(3600),
        requote_threshold_bps: 50,
        tick: Duration::from_millis(100),
        market: info.params,
    };
    let limits = RiskLimits {
        max_position_lots: 40,
        max_order_notional: u128::MAX,
        max_drawdown: u128::MAX,
    };
    let kill = KillSwitch::default();
    let reference = FixedSource(info.units.parse_price("1.5").expect("price"));
    let mut mm = MarketMaker::new(
        venue,
        reference,
        info.units,
        settings,
        RiskState::new(limits),
        kill.clone(),
    );

    // First tick: a two-sided quote around 1.500, 1% each side.
    let TickOutcome::Requoted(first) = mm.tick().await else {
        panic!("the first tick must quote")
    };
    let bid = *first.iter().find(|q| q.side == Side::Bid).expect("bid");
    let ask = *first.iter().find(|q| q.side == Side::Ask).expect("ask");
    assert_eq!((bid.price.get(), ask.price.get()), (1_485, 1_515));
    let before = mm.venue_mut().snapshot().await.expect("snapshot");
    assert_eq!(before.resting.len(), 2, "both quotes rest on-chain");

    // Nothing changed: no transaction.
    assert_eq!(mm.tick().await, TickOutcome::Held);

    // A taker sells 10 lots into our bid.
    chain
        .send(
            &[client::place_order(
                &m.keys,
                &taker.pubkey(),
                order(
                    SideArg::Ask,
                    bid.price.get(),
                    10,
                    OrderTypeArg::ImmediateOrCancel,
                    1,
                ),
            )],
            &[&taker],
        )
        .await;

    // The bot cranks the fill into its account, sees the inventory change
    // and re-quotes lower on both sides (long inventory skews down).
    let TickOutcome::Requoted(second) = mm.tick().await else {
        panic!("a fill must trigger a re-quote")
    };
    let after = mm.venue_mut().snapshot().await.expect("snapshot");
    assert_eq!(after.base_atoms - before.base_atoms, 10 * 1_000_000);
    let bid2 = second.iter().find(|q| q.side == Side::Bid).expect("bid");
    let ask2 = second.iter().find(|q| q.side == Side::Ask).expect("ask");
    assert!(bid2.price < bid.price, "bid skewed down: {bid2:?}");
    assert!(ask2.price < ask.price, "ask skewed down: {ask2:?}");
    assert_eq!(after.resting.len(), 2);
    assert!(
        after.resting.iter().all(|id| !before.resting.contains(id)),
        "old quotes were replaced"
    );

    // Kill switch: everything is cancelled and quoting stops.
    kill.trip();
    assert!(matches!(mm.tick().await, TickOutcome::Halted(_)));
    let end = mm.venue_mut().snapshot().await.expect("snapshot");
    assert!(end.resting.is_empty());
}
