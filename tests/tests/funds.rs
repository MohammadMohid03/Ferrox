//! `deposit`, `withdraw` and `settle_funds`.

// `TxResult` mirrors LiteSVM's own large error type; boxing it in tests buys nothing.
#![allow(clippy::result_large_err)]

mod common;

use anchor_lang::solana_program::instruction::AccountMeta;
use common::*;
use ferrox_client::{self as client, SideArg};
use solana_keypair::Keypair;
use solana_signer::Signer;

#[test]
fn deposit_credits_free_balance() {
    let mut env = Env::new();
    let t = env.trader(7_000_000_000, 9_000_000);
    let oo = env.open_orders(&t.key());
    assert_eq!(
        (oo.state.base_free, oo.state.quote_free),
        (7_000_000_000, 9_000_000)
    );
    assert_eq!(env.vault_balances(), (7_000_000_000, 9_000_000));
    assert_eq!(token_balance(&env.svm, &t.base), 0);
    // Deposit only one side.
    mint_to(
        &mut env.svm,
        &env.payer,
        &env.keys.quote_mint,
        &t.quote,
        &env.mint_authority.insecure_clone(),
        5,
        SPL_TOKEN,
    );
    ok(env.send(
        &[client::deposit(
            &env.keys,
            &t.key(),
            &t.base,
            &t.quote,
            0,
            5,
        )],
        &[&t.kp],
    ));
    assert_eq!(env.open_orders(&t.key()).state.quote_free, 9_000_005);
}

#[test]
fn deposit_zero_rejected() {
    let mut env = Env::new();
    let t = env.trader(1, 1);
    let ix = client::deposit(&env.keys, &t.key(), &t.base, &t.quote, 0, 0);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "ZeroAmount");
}

#[test]
fn deposit_more_than_wallet_fails_atomically() {
    let mut env = Env::new();
    let t = env.trader(0, 0);
    let ix = client::deposit(&env.keys, &t.key(), &t.base, &t.quote, 1, 0);
    assert_fails_with(env.send(&[ix], &[&t.kp]), "insufficient funds");
    assert_eq!(
        env.open_orders(&t.key()).state.base_free,
        0,
        "credit rolled back"
    );
}

#[test]
fn deposit_rejects_wrong_mint_account() {
    let mut env = Env::new();
    let t = env.trader(10, 10);
    // Base and quote token accounts swapped.
    let ix = client::deposit(&env.keys, &t.key(), &t.quote, &t.base, 1, 1);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "ConstraintTokenMint");
}

#[test]
fn deposit_rejects_fake_vault() {
    let mut env = Env::new();
    let t = env.trader(10, 10);
    let attacker_vault = create_token_account(
        &mut env.svm,
        &env.payer,
        &env.keys.base_mint,
        &t.key(),
        SPL_TOKEN,
    );
    let mut keys = env.keys;
    keys.base_vault = attacker_vault;
    let ix = client::deposit(&keys, &t.key(), &t.base, &t.quote, 1, 0);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "ConstraintHasOne");
}

#[test]
fn deposit_rejects_spoofed_market_authority() {
    let mut env = Env::new();
    let t = env.trader(10, 10);
    let mut keys = env.keys;
    keys.market_authority = Keypair::new().pubkey();
    let ix = client::deposit(&keys, &t.key(), &t.base, &t.quote, 1, 0);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "ConstraintSeeds");
}

#[test]
fn deposit_into_someone_elses_open_orders_rejected() {
    let mut env = Env::new();
    let victim = env.trader(0, 0);
    let t = env.trader(10, 10);
    let mut ix = client::deposit(&env.keys, &t.key(), &t.base, &t.quote, 1, 0);
    // Replace the open-orders account with the victim's (PDA of another owner).
    let oo_index = 9;
    assert_eq!(ix.accounts[oo_index].pubkey, env.keys.open_orders(&t.key()));
    ix.accounts[oo_index] = AccountMeta::new(env.keys.open_orders(&victim.key()), false);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "ConstraintSeeds");
}

#[test]
fn withdraw_free_only() {
    let mut env = Env::new();
    let t = env.trader(5_000_000_000, 1_000_000);
    ok(env.place(&t, limit(SideArg::Ask, 1_000, 2_000))); // locks 2e9 base
    let ix = client::withdraw(&env.keys, &t.key(), &t.base, &t.quote, 3_000_000_001, 0);
    assert_anchor_err(env.send(&[ix], &[&t.kp]), "InsufficientFunds");
    let ix = client::withdraw(
        &env.keys,
        &t.key(),
        &t.base,
        &t.quote,
        3_000_000_000,
        1_000_000,
    );
    ok(env.send(&[ix], &[&t.kp]));
    assert_eq!(token_balance(&env.svm, &t.base), 3_000_000_000);
    assert_eq!(token_balance(&env.svm, &t.quote), 1_000_000);
    let oo = env.open_orders(&t.key());
    assert_eq!(
        (oo.state.base_free, oo.state.base_locked),
        (0, 2_000_000_000)
    );
    env.assert_conserved(&[&t]);
}

#[test]
fn withdraw_to_third_party_account_allowed_for_owner() {
    let mut env = Env::new();
    let t = env.trader(100, 0);
    let other = env.wallet(0, 0);
    let ix = client::withdraw(&env.keys, &t.key(), &other.base, &other.quote, 100, 0);
    ok(env.send(&[ix], &[&t.kp]));
    assert_eq!(token_balance(&env.svm, &other.base), 100);
}

#[test]
fn withdraw_requires_owner_signature() {
    let mut env = Env::new();
    let victim = env.trader(100, 0);
    let thief = env.wallet(0, 0);
    // The thief names the victim as owner but cannot sign for them.
    let mut ix = client::withdraw(&env.keys, &victim.key(), &thief.base, &thief.quote, 100, 0);
    ix.accounts[0].is_signer = false;
    assert_anchor_err(env.send(&[ix], &[&thief.kp]), "AccountNotSigner");
    // Signing as themselves derives their own (non-existent) open orders.
    let ix = client::withdraw(&env.keys, &thief.key(), &thief.base, &thief.quote, 100, 0);
    assert!(env.send(&[ix], &[&thief.kp]).is_err());
    assert_eq!(env.open_orders(&victim.key()).state.base_free, 100);
}

#[test]
fn settle_funds_is_permissionless_but_pays_owner_only() {
    let mut env = Env::new();
    let maker = env.trader(10_000_000_000, 0);
    let taker = env.trader(0, 100_000_000);
    ok(env.place(&maker, limit(SideArg::Ask, 1_000, 10)));
    ok(env.place(&taker, limit(SideArg::Bid, 1_000, 10)));
    env.crank();

    // A random cranker settles for the maker.
    let cranker = Keypair::new();
    env.svm.airdrop(&cranker.pubkey(), 1_000_000_000).unwrap();
    let ix = client::settle_funds(&env.keys, &maker.key(), &maker.base, &maker.quote);
    ok(send(&mut env.svm, &cranker, &[ix], &[]));
    let notional: u64 = 1_000 * 10;
    let maker_fee = (notional * 5).div_ceil(10_000);
    assert_eq!(token_balance(&env.svm, &maker.quote), notional - maker_fee);
    assert_eq!(
        token_balance(&env.svm, &maker.base),
        10_000_000_000 - 10_000_000
    );
    let oo = env.open_orders(&maker.key());
    assert_eq!((oo.state.base_free, oo.state.quote_free), (0, 0));

    // Redirecting to the cranker's own token account is rejected.
    let cranker_accts = env.wallet(0, 0);
    let ix = client::settle_funds(
        &env.keys,
        &taker.key(),
        &cranker_accts.base,
        &cranker_accts.quote,
    );
    assert_anchor_err(
        send(&mut env.svm, &cranker, &[ix], &[]),
        "ConstraintTokenOwner",
    );
    env.assert_conserved(&[&maker, &taker]);
}
