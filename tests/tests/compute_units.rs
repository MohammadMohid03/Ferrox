//! Compute-unit report. Run with
//! `cargo test -p ferrox-tests --test compute_units -- --nocapture`
//! and copy the table into `docs/BENCHMARKS.md`.
//!
//! Also acts as a regression guard: every instruction must stay within the
//! budget below (well under the 200k default per-instruction limit).

// `TxResult` mirrors LiteSVM's own large error type; boxing it in tests buys nothing.
#![allow(clippy::result_large_err)]

mod common;

use common::*;
use ferrox_client::{self as client, OrderTypeArg, SideArg};

const BUDGET: u64 = 200_000;

fn row(table: &mut Vec<(String, u64)>, name: &str, cu: u64) {
    assert!(cu < BUDGET, "{name} used {cu} CU");
    table.push((name.to_string(), cu));
}

#[test]
fn compute_unit_report() {
    let mut table = Vec::new();

    // initialize_market (book accounts are created in the same tx; measure
    // the market init alone by creating them first).
    {
        let mut svm = new_svm();
        let payer = solana_keypair::Keypair::new();
        let authority = solana_keypair::Keypair::new();
        use solana_signer::Signer;
        svm.airdrop(&payer.pubkey(), 100_000_000_000).unwrap();
        let bm = create_mint(&mut svm, &payer, &payer.pubkey(), 9, SPL_TOKEN);
        let qm = create_mint(&mut svm, &payer, &payer.pubkey(), 6, SPL_TOKEN);
        let (kps, ixs) = book_accounts(&svm, &payer.pubkey());
        ok(send(&mut svm, &payer, &ixs, &[&kps[0], &kps[1], &kps[2]]));
        let keys = ferrox_client::MarketKeys::derive(
            authority.pubkey(),
            bm,
            qm,
            SPL_TOKEN,
            SPL_TOKEN,
            kps[0].pubkey(),
            kps[1].pubkey(),
            kps[2].pubkey(),
        );
        let ix = client::initialize_market(&keys, &payer.pubkey(), DEFAULT_ARGS);
        let cu = ok(send(&mut svm, &payer, &[ix], &[&authority])).compute_units_consumed;
        row(&mut table, "initialize_market", cu);
    }

    let mut env = Env::new();
    let maker = env.wallet(1_000_000_000_000, 1_000_000_000_000);
    let cu = ok(env.send(
        &[client::create_open_orders(
            &env.keys,
            &env.payer.pubkey(),
            &maker.key(),
        )],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "create_open_orders", cu);
    let cu = ok(env.send(
        &[client::deposit(
            &env.keys,
            &maker.key(),
            &maker.base,
            &maker.quote,
            500_000_000_000,
            500_000_000_000,
        )],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "deposit (base + quote)", cu);
    let taker = env.trader(500_000_000_000, 500_000_000_000);

    // Resting orders on an empty book, then on a deeper book.
    let cu = ok(env.place(&maker, limit(SideArg::Ask, 10_000, 1))).compute_units_consumed;
    row(&mut table, "place_order: post (empty book)", cu);
    for i in 1..30 {
        ok(env.place(&maker, limit(SideArg::Ask, 10_000 + i, 1)));
    }
    let cu = ok(env.place(&maker, limit(SideArg::Ask, 10_050, 1))).compute_units_consumed;
    row(&mut table, "place_order: post (31 resting)", cu);

    let ioc = |lots| {
        with_type(
            limit(SideArg::Bid, 20_000, lots),
            OrderTypeArg::ImmediateOrCancel,
        )
    };
    let cu = ok(env.place(&taker, ioc(1))).compute_units_consumed;
    row(&mut table, "place_order: take 1 fill", cu);
    let cu = ok(env.place(&taker, ioc(4))).compute_units_consumed;
    row(&mut table, "place_order: take 4 fills", cu);
    let cu = ok(env.place(&taker, ioc(16))).compute_units_consumed;
    row(&mut table, "place_order: take 16 fills", cu);

    let cu = ok(env.send(
        &[client::cancel_order_by_client_id(
            &env.keys,
            &maker.key(),
            limit(SideArg::Ask, 10_050, 1).client_order_id,
        )],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "cancel_order_by_client_id", cu);

    let maker_oo = env.keys.open_orders(&maker.key());
    let cu = ok(env.send(&[client::consume_events(&env.keys, &[maker_oo], 1)], &[]))
        .compute_units_consumed;
    row(&mut table, "consume_events: 1 event", cu);
    let cu = ok(env.send(&[client::consume_events(&env.keys, &[maker_oo], 16)], &[]))
        .compute_units_consumed;
    row(&mut table, "consume_events: 16 events", cu);
    env.crank();

    let id = env
        .open_orders(&maker.key())
        .state
        .slots
        .iter()
        .find(|s| s.used())
        .unwrap()
        .order_id
        .get();
    let cu = ok(env.send(
        &[client::cancel_order(&env.keys, &maker.key(), id)],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "cancel_order", cu);
    let cu = ok(env.send(
        &[client::cancel_all(&env.keys, &maker.key(), 32)],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "cancel_all (8 orders)", cu);

    let cu = ok(env.send(
        &[client::withdraw(
            &env.keys,
            &maker.key(),
            &maker.base,
            &maker.quote,
            1,
            1,
        )],
        &[&maker.kp],
    ))
    .compute_units_consumed;
    row(&mut table, "withdraw (base + quote)", cu);
    let cu = ok(env.send(
        &[client::settle_funds(
            &env.keys,
            &maker.key(),
            &maker.base,
            &maker.quote,
        )],
        &[],
    ))
    .compute_units_consumed;
    row(&mut table, "settle_funds", cu);
    let dest = create_token_account(
        &mut env.svm,
        &env.payer,
        &env.keys.quote_mint,
        &env.authority.pubkey(),
        SPL_TOKEN,
    );
    let authority = env.authority.insecure_clone();
    let cu = ok(env.send(&[client::collect_fees(&env.keys, &dest)], &[&authority]))
        .compute_units_consumed;
    row(&mut table, "collect_fees", cu);

    // Deepest sweep the program allows: 64 makers' orders in one order.
    {
        let mut env = Env::new();
        let makers: Vec<Trader> = (0..2).map(|_| env.trader(1_000_000_000_000, 0)).collect();
        let taker = env.trader(0, 1_000_000_000_000);
        for (m, maker) in makers.iter().enumerate() {
            for i in 0..32u64 {
                ok(env.place(maker, limit(SideArg::Ask, 10_000 + 2 * i + m as u64, 1)));
            }
        }
        let mut sweep = with_type(
            limit(SideArg::Bid, 20_000, 64),
            OrderTypeArg::ImmediateOrCancel,
        );
        sweep.max_fills = 64;
        let cu = ok(env.place(&taker, sweep)).compute_units_consumed;
        row(&mut table, "place_order: take 64 fills", cu);
    }

    // Stress shapes: a deep un-cranked queue, and a crank across makers.
    {
        let mut env = Env::new();
        let maker = env.trader(1_000_000_000_000, 0);
        let taker = env.trader(0, 1_000_000_000_000);
        ok(env.place(&maker, limit(SideArg::Ask, 10_000, 400)));
        let ioc = with_type(
            limit(SideArg::Bid, 10_000, 1),
            OrderTypeArg::ImmediateOrCancel,
        );
        for i in 0..200u64 {
            let mut o = ioc;
            o.client_order_id = i;
            ok(env.place(&taker, o));
        }
        let cu = ok(env.place(&taker, ioc)).compute_units_consumed;
        row(
            &mut table,
            "place_order: take 1 fill (200 events queued)",
            cu,
        );
    }
    {
        let mut env = Env::new();
        let makers: Vec<Trader> = (0..4).map(|_| env.trader(1_000_000_000_000, 0)).collect();
        let taker = env.trader(0, 1_000_000_000_000);
        for i in 0..4u64 {
            for m in &makers {
                ok(env.place(m, limit(SideArg::Ask, 10_000 + i, 1)));
            }
        }
        ok(env.place(
            &taker,
            with_type(
                limit(SideArg::Bid, 20_000, 16),
                OrderTypeArg::ImmediateOrCancel,
            ),
        ));
        let accounts: Vec<_> = makers
            .iter()
            .map(|m| env.keys.open_orders(&m.key()))
            .collect();
        let cu = ok(env.send(&[client::consume_events(&env.keys, &accounts, 16)], &[]))
            .compute_units_consumed;
        row(&mut table, "consume_events: 16 events, 4 makers", cu);
    }

    println!("\n| Instruction | Compute units |\n|---|---:|");
    for (name, cu) in &table {
        println!("| {name} | {cu} |");
    }
}

use solana_signer::Signer as _;
