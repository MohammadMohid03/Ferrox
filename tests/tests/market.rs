//! `initialize_market`, `create_open_orders` and `collect_fees`.

// `TxResult` mirrors LiteSVM's own large error type; boxing it in tests buys nothing.
#![allow(clippy::result_large_err)]

mod common;

use anchor_lang::solana_program::instruction::AccountMeta;
use anchor_lang::solana_program::program_pack::Pack;
use anchor_spl::token_2022::spl_token_2022;
use anchor_spl::token_2022::spl_token_2022::extension::ExtensionType;
use common::*;
use ferrox_client::{self as client, InitializeMarketArgs, MarketKeys, SideArg};
use solana_keypair::Keypair;
use solana_signer::Signer;

struct Fresh {
    svm: litesvm::LiteSVM,
    payer: Keypair,
    authority: Keypair,
    base_mint: anchor_lang::prelude::Pubkey,
    quote_mint: anchor_lang::prelude::Pubkey,
}

fn fresh() -> Fresh {
    let mut svm = new_svm();
    let payer = Keypair::new();
    let authority = Keypair::new();
    svm.airdrop(&payer.pubkey(), 100_000_000_000).unwrap();
    let base_mint = create_mint(&mut svm, &payer, &payer.pubkey(), 9, SPL_TOKEN);
    let quote_mint = create_mint(&mut svm, &payer, &payer.pubkey(), 6, SPL_TOKEN);
    Fresh {
        svm,
        payer,
        authority,
        base_mint,
        quote_mint,
    }
}

fn try_init(
    f: &mut Fresh,
    args: InitializeMarketArgs,
    tweak: impl FnOnce(&mut MarketKeys),
) -> TxResult {
    let (kps, mut ixs) = book_accounts(&f.svm, &f.payer.pubkey());
    let mut keys = MarketKeys::derive(
        f.authority.pubkey(),
        f.base_mint,
        f.quote_mint,
        SPL_TOKEN,
        SPL_TOKEN,
        kps[0].pubkey(),
        kps[1].pubkey(),
        kps[2].pubkey(),
    );
    tweak(&mut keys);
    ixs.push(client::initialize_market(&keys, &f.payer.pubkey(), args));
    send(
        &mut f.svm,
        &f.payer,
        &ixs,
        &[&f.authority, &kps[0], &kps[1], &kps[2]],
    )
}

#[test]
fn initialize_market_sets_state() {
    let env = Env::new();
    let m = env.market();
    assert_eq!(m.authority, env.authority.pubkey());
    assert_eq!(m.base_vault, env.keys.base_vault);
    assert_eq!(m.bids, env.keys.bids);
    assert_eq!(m.base_lot_size, DEFAULT_ARGS.base_lot_size);
    assert_eq!(m.taker_fee_bps, 20);
    assert_eq!(m.base_decimals, BASE_DECIMALS);
    assert_eq!(m.order_seq, 0);
    let vault = env.svm.get_account(&env.keys.base_vault).unwrap();
    let vault = spl_token_2022::state::Account::unpack(&vault.data).unwrap();
    assert_eq!(vault.owner, env.keys.market_authority, "vault owned by PDA");
    assert_eq!(env.book(SideArg::Bid).side, 0);
    assert_eq!(env.book(SideArg::Ask).side, 1);
    assert_eq!(env.book(SideArg::Bid).market, env.keys.market);
}

#[test]
fn initialize_market_with_token_2022() {
    let mut env = Env::with_programs(DEFAULT_ARGS, TOKEN_2022, TOKEN_2022);
    let a = env.trader(5_000_000_000, 5_000_000);
    let b = env.trader(5_000_000_000, 5_000_000);
    ok(env.place(&a, limit(SideArg::Ask, 1_000, 3)));
    ok(env.place(&b, limit(SideArg::Bid, 1_000, 3)));
    env.crank();
    env.assert_conserved(&[&a, &b]);
}

#[test]
fn rejects_invalid_params() {
    let mut f = fresh();
    for args in [
        InitializeMarketArgs {
            base_lot_size: 0,
            ..DEFAULT_ARGS
        },
        InitializeMarketArgs {
            quote_tick_size: 0,
            ..DEFAULT_ARGS
        },
        InitializeMarketArgs {
            taker_fee_bps: 1_001,
            maker_fee_bps: 0,
            ..DEFAULT_ARGS
        },
        InitializeMarketArgs {
            taker_fee_bps: 10,
            maker_fee_bps: 11,
            ..DEFAULT_ARGS
        },
    ] {
        assert_anchor_err(try_init(&mut f, args, |_| {}), "InvalidMarketParams");
    }
}

#[test]
fn rejects_same_mint() {
    let mut f = fresh();
    f.quote_mint = f.base_mint;
    assert_anchor_err(try_init(&mut f, DEFAULT_ARGS, |_| {}), "SameMint");
}

#[test]
fn rejects_duplicate_book_accounts() {
    let mut f = fresh();
    let res = try_init(&mut f, DEFAULT_ARGS, |k| k.asks = k.bids);
    assert!(res.is_err(), "bids == asks must be rejected");
}

#[test]
fn rejects_wrong_size_book_account() {
    let mut f = fresh();
    let small = Keypair::new();
    let lamports = f.svm.minimum_balance_for_rent_exemption(1_000);
    ok(send(
        &mut f.svm,
        &f.payer,
        &[client::create_program_account(
            &f.payer.pubkey(),
            &small.pubkey(),
            lamports,
            1_000,
        )],
        &[&small],
    ));
    let (kps, mut ixs) = book_accounts(&f.svm, &f.payer.pubkey());
    let keys = MarketKeys::derive(
        f.authority.pubkey(),
        f.base_mint,
        f.quote_mint,
        SPL_TOKEN,
        SPL_TOKEN,
        small.pubkey(),
        kps[1].pubkey(),
        kps[2].pubkey(),
    );
    ixs.remove(0);
    ixs.push(client::initialize_market(
        &keys,
        &f.payer.pubkey(),
        DEFAULT_ARGS,
    ));
    let res = send(
        &mut f.svm,
        &f.payer,
        &ixs,
        &[&f.authority, &kps[1], &kps[2]],
    );
    assert_anchor_err(res, "InvalidAccountSize");
}

#[test]
fn rejects_missing_authority_signature() {
    let mut f = fresh();
    let (kps, mut ixs) = book_accounts(&f.svm, &f.payer.pubkey());
    let keys = MarketKeys::derive(
        f.authority.pubkey(),
        f.base_mint,
        f.quote_mint,
        SPL_TOKEN,
        SPL_TOKEN,
        kps[0].pubkey(),
        kps[1].pubkey(),
        kps[2].pubkey(),
    );
    let mut ix = client::initialize_market(&keys, &f.payer.pubkey(), DEFAULT_ARGS);
    ix.accounts[1] = AccountMeta::new_readonly(f.authority.pubkey(), false);
    ixs.push(ix);
    let res = send(&mut f.svm, &f.payer, &ixs, &[&kps[0], &kps[1], &kps[2]]);
    assert_anchor_err(res, "AccountNotSigner");
}

#[test]
fn rejects_book_account_not_owned_by_program() {
    let mut f = fresh();
    let foreign = Keypair::new();
    let space = client::book_side_space();
    let lamports = f.svm.minimum_balance_for_rent_exemption(space);
    // Same size, but owned by the token program instead of Ferrox.
    ok(send(
        &mut f.svm,
        &f.payer,
        &[create_account(
            &f.payer.pubkey(),
            &foreign.pubkey(),
            lamports,
            space,
            &SPL_TOKEN,
        )],
        &[&foreign],
    ));
    let (kps, mut ixs) = book_accounts(&f.svm, &f.payer.pubkey());
    ixs.remove(0);
    let keys = MarketKeys::derive(
        f.authority.pubkey(),
        f.base_mint,
        f.quote_mint,
        SPL_TOKEN,
        SPL_TOKEN,
        foreign.pubkey(),
        kps[1].pubkey(),
        kps[2].pubkey(),
    );
    ixs.push(client::initialize_market(
        &keys,
        &f.payer.pubkey(),
        DEFAULT_ARGS,
    ));
    let res = send(
        &mut f.svm,
        &f.payer,
        &ixs,
        &[&f.authority, &kps[1], &kps[2]],
    );
    assert_anchor_err(res, "AccountOwnedByWrongProgram");
}

#[test]
fn rejects_reinitialization() {
    let mut f = fresh();
    ok(try_init(&mut f, DEFAULT_ARGS, |_| {}));
    // Same pair + authority => same market PDA, which already exists.
    assert_fails_with(try_init(&mut f, DEFAULT_ARGS, |_| {}), "already in use");
}

#[test]
fn rejects_transfer_fee_mint() {
    let mut f = fresh();
    let mint = Keypair::new();
    let space = ExtensionType::try_calculate_account_len::<spl_token_2022::state::Mint>(&[
        ExtensionType::TransferFeeConfig,
    ])
    .unwrap();
    let lamports = f.svm.minimum_balance_for_rent_exemption(space);
    let ixs = [
        create_account(
            &f.payer.pubkey(),
            &mint.pubkey(),
            lamports,
            space,
            &TOKEN_2022,
        ),
        spl_token_2022::extension::transfer_fee::instruction::initialize_transfer_fee_config(
            &TOKEN_2022,
            &mint.pubkey(),
            None,
            None,
            100,
            1_000,
        )
        .unwrap(),
        spl_token_2022::instruction::initialize_mint2(
            &TOKEN_2022,
            &mint.pubkey(),
            &f.payer.pubkey(),
            None,
            6,
        )
        .unwrap(),
    ];
    ok(send(&mut f.svm, &f.payer, &ixs, &[&mint]));
    let (kps, mut ixs) = book_accounts(&f.svm, &f.payer.pubkey());
    let keys = MarketKeys::derive(
        f.authority.pubkey(),
        f.base_mint,
        mint.pubkey(),
        SPL_TOKEN,
        TOKEN_2022,
        kps[0].pubkey(),
        kps[1].pubkey(),
        kps[2].pubkey(),
    );
    ixs.push(client::initialize_market(
        &keys,
        &f.payer.pubkey(),
        DEFAULT_ARGS,
    ));
    let res = send(
        &mut f.svm,
        &f.payer,
        &ixs,
        &[&f.authority, &kps[0], &kps[1], &kps[2]],
    );
    assert_anchor_err(res, "UnsupportedMintExtension");
}

#[test]
fn rejects_mismatched_token_program() {
    let mut f = fresh();
    // Mint is classic SPL but the instruction claims Token-2022.
    let res = try_init(&mut f, DEFAULT_ARGS, |k| k.base_token_program = TOKEN_2022);
    assert!(res.is_err());
}

#[test]
fn create_open_orders_once_per_owner() {
    let mut env = Env::new();
    let t = env.wallet(0, 0);
    let ix = client::create_open_orders(&env.keys, &env.payer.pubkey(), &t.key());
    ok(env.send(std::slice::from_ref(&ix), &[&t.kp]));
    let oo = env.open_orders(&t.key());
    assert_eq!(oo.owner, t.key());
    assert_eq!(oo.market, env.keys.market);
    assert_eq!(oo.state.open_order_count(), 0);
    assert_fails_with(env.send(&[ix], &[&t.kp]), "already in use");
}

#[test]
fn create_open_orders_requires_owner_signature() {
    let mut env = Env::new();
    let t = env.wallet(0, 0);
    let mut ix = client::create_open_orders(&env.keys, &env.payer.pubkey(), &t.key());
    ix.accounts[1].is_signer = false;
    assert_anchor_err(env.send(&[ix], &[]), "AccountNotSigner");
}

#[test]
fn collect_fees_authority_only() {
    let mut env = Env::new();
    let maker = env.trader(10_000_000_000, 0);
    let taker = env.trader(0, 1_000_000_000);
    let dest = create_token_account(
        &mut env.svm,
        &env.payer,
        &env.keys.quote_mint,
        &env.authority.pubkey(),
        SPL_TOKEN,
    );

    // Nothing to collect yet.
    let ix = client::collect_fees(&env.keys, &dest);
    assert_anchor_err(
        env.send(
            std::slice::from_ref(&ix),
            &[&env.authority.insecure_clone()],
        ),
        "NoFeesToCollect",
    );

    ok(env.place(&maker, limit(SideArg::Ask, 50_000, 100)));
    ok(env.place(&taker, limit(SideArg::Bid, 50_000, 100)));
    env.crank();
    let notional: u64 = 50_000 * 100;
    let expected = notional * 20 / 10_000 + notional * 5 / 10_000;
    assert_eq!(env.market().fees_accrued, expected);

    // Someone else cannot collect, even naming themselves as authority.
    let thief = Keypair::new();
    env.svm.airdrop(&thief.pubkey(), 1_000_000_000).unwrap();
    let mut bad = client::collect_fees(&env.keys, &dest);
    bad.accounts[0] = AccountMeta::new_readonly(thief.pubkey(), true);
    assert_anchor_err(env.send(&[bad], &[&thief]), "ConstraintHasOne");

    let authority = env.authority.insecure_clone();
    ok(env.send(&[ix], &[&authority]));
    assert_eq!(token_balance(&env.svm, &dest), expected);
    let m = env.market();
    assert_eq!((m.fees_accrued, m.fees_collected), (0, expected));
    env.assert_conserved(&[&maker, &taker]);
}

#[test]
fn collect_fees_rejects_fake_vault() {
    let mut env = Env::new();
    let fake_vault = create_token_account(
        &mut env.svm,
        &env.payer,
        &env.keys.quote_mint,
        &env.authority.pubkey(),
        SPL_TOKEN,
    );
    let dest = create_token_account(
        &mut env.svm,
        &env.payer,
        &env.keys.quote_mint,
        &env.authority.pubkey(),
        SPL_TOKEN,
    );
    let mut keys = env.keys;
    keys.quote_vault = fake_vault;
    let ix = client::collect_fees(&keys, &dest);
    let authority = env.authority.insecure_clone();
    assert_anchor_err(env.send(&[ix], &[&authority]), "ConstraintHasOne");
}
