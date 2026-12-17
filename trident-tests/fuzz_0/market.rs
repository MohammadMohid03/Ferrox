//! Chain plumbing for the fuzz test: market setup, conversions between the
//! SDK's Solana 4 types and Trident's Solana 2 types, and state reads.
//!
//! Instructions come from `ferrox-client`, the same builders the indexer,
//! the bot and the LiteSVM suite use, so the fuzzer exercises the real
//! account lists and encodings.

use anchor_lang::prelude::Pubkey as APubkey;
use anchor_lang::solana_program::instruction::Instruction as AInstruction;
use anchor_lang::{AccountDeserialize, Discriminator};
use bytemuck::{Pod, Zeroable};
use ferrox_client::{self as client, InitializeMarketArgs, MarketKeys};
use ferrox_clob::state::{BookSide, EventQueueAccount, Market, OpenOrders};
use trident_fuzz::fuzzing::solana_sdk::rent::Rent;
use trident_fuzz::fuzzing::*;
use trident_fuzz::invariant;

/// Classic SPL Token program.
pub const TOKEN: APubkey = APubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
/// Number of traders per iteration.
pub const TRADERS: usize = 3;
/// Initial deposit per trader: 200 lots of base, and quote for ~200 lots at 1.000.
pub const BASE_DEPOSIT: u64 = 200_000_000;
/// See [`BASE_DEPOSIT`].
pub const QUOTE_DEPOSIT: u64 = 200_000;

/// Solana 4 → Solana 2 public key.
pub fn t(p: &APubkey) -> Pubkey {
    Pubkey::new_from_array(p.to_bytes())
}

/// Solana 2 → Solana 4 public key.
pub fn a(p: &Pubkey) -> APubkey {
    APubkey::new_from_array(p.to_bytes())
}

/// Solana 4 → Solana 2 instruction.
pub fn ix(i: AInstruction) -> Instruction {
    Instruction {
        program_id: t(&i.program_id),
        accounts: i
            .accounts
            .iter()
            .map(|m| AccountMeta {
                pubkey: t(&m.pubkey),
                is_signer: m.is_signer,
                is_writable: m.is_writable,
            })
            .collect(),
        data: i.data,
    }
}

/// One trader: wallet, token accounts.
#[derive(Clone, Copy, Debug)]
pub struct Trader {
    /// Wallet.
    pub owner: APubkey,
    /// Base token account.
    pub base: APubkey,
    /// Quote token account.
    pub quote: APubkey,
}

/// Everything one iteration trades on.
#[derive(Clone, Debug)]
pub struct Env {
    /// Market keys.
    pub keys: MarketKeys,
    /// Traders.
    pub traders: Vec<Trader>,
}

/// Sends `ixs`; panics (an invariant failure) if setup fails.
pub fn must(trident: &mut Trident, ixs: &[Instruction], what: &str) {
    let r = trident.process_transaction(ixs, Some(what));
    invariant!(
        r.is_success(),
        "{what} failed: {:?}\n{}",
        r.status(),
        r.logs()
    );
}

/// Creates mints, a market with random valid fees, and funded traders.
pub fn setup(trident: &mut Trident) -> Env {
    let payer = trident.payer().pubkey();
    let mint_authority = trident.random_pubkey();
    let base_mint = trident.random_pubkey();
    let quote_mint = trident.random_pubkey();
    let ixs = trident.initialize_mint(&payer, &base_mint, 9, &mint_authority, None);
    must(trident, &ixs, "base mint");
    let ixs = trident.initialize_mint(&payer, &quote_mint, 6, &mint_authority, None);
    must(trident, &ixs, "quote mint");

    let rent: Rent = trident.get_sysvar();
    let authority = a(&trident.random_pubkey());
    let (bids, asks, eq) = (
        trident.random_pubkey(),
        trident.random_pubkey(),
        trident.random_pubkey(),
    );
    let mut ixs = Vec::new();
    for (key, size) in [
        (bids, client::book_side_space()),
        (asks, client::book_side_space()),
        (eq, client::event_queue_space()),
    ] {
        ixs.push(ix(client::create_program_account(
            &a(&payer),
            &a(&key),
            rent.minimum_balance(size),
            size,
        )));
    }
    must(trident, &ixs, "book accounts");

    let keys = MarketKeys::derive(
        authority,
        a(&base_mint),
        a(&quote_mint),
        TOKEN,
        TOKEN,
        a(&bids),
        a(&asks),
        a(&eq),
    );
    let taker_fee_bps: u16 = trident.random_from_range(0..=50);
    let maker_fee_bps: u16 = trident.random_from_range(0..=taker_fee_bps);
    let args = InitializeMarketArgs {
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
        taker_fee_bps,
        maker_fee_bps,
    };
    must(
        trident,
        &[ix(client::initialize_market(&keys, &a(&payer), args))],
        "initialize_market",
    );

    let mut traders = Vec::with_capacity(TRADERS);
    for _ in 0..TRADERS {
        let owner = trident.random_pubkey();
        let (base, quote) = (trident.random_pubkey(), trident.random_pubkey());
        let mut ixs = trident.initialize_token_account(&payer, &base, &base_mint, &owner);
        ixs.extend(trident.initialize_token_account(&payer, &quote, &quote_mint, &owner));
        ixs.push(trident.mint_to(&base, &base_mint, &mint_authority, BASE_DEPOSIT));
        ixs.push(trident.mint_to(&quote, &quote_mint, &mint_authority, QUOTE_DEPOSIT));
        must(trident, &ixs, "token accounts");
        let tr = Trader {
            owner: a(&owner),
            base: a(&base),
            quote: a(&quote),
        };
        must(
            trident,
            &[
                ix(client::create_open_orders(&keys, &a(&payer), &tr.owner)),
                ix(client::deposit(
                    &keys,
                    &tr.owner,
                    &tr.base,
                    &tr.quote,
                    BASE_DEPOSIT,
                    QUOTE_DEPOSIT,
                )),
            ],
            "open orders + deposit",
        );
        traders.push(tr);
    }
    Env { keys, traders }
}

/// Copies a zero-copy account body into an aligned allocation.
fn load_zc<T: Pod + Zeroable + Discriminator>(trident: &Trident, key: &APubkey) -> Box<T> {
    let acc = trident.get_account(&t(key));
    let body = acc.data().strip_prefix(T::DISCRIMINATOR);
    invariant!(body.is_some(), "{key}: wrong discriminator");
    let body = body.unwrap_or_default();
    invariant!(
        body.len() >= core::mem::size_of::<T>(),
        "{key}: account too small"
    );
    let mut out: Box<T> = bytemuck::zeroed_box();
    bytemuck::bytes_of_mut(out.as_mut()).copy_from_slice(&body[..core::mem::size_of::<T>()]);
    out
}

/// The market account.
pub fn market(trident: &Trident, env: &Env) -> Market {
    let acc = trident.get_account(&t(&env.keys.market));
    let m = Market::try_deserialize(&mut acc.data());
    invariant!(m.is_ok(), "market does not deserialize");
    m.unwrap_or_else(|_| unreachable!())
}

/// A trader's `OpenOrders`.
pub fn open_orders(trident: &Trident, env: &Env, owner: &APubkey) -> Box<OpenOrders> {
    load_zc(trident, &env.keys.open_orders(owner))
}

/// One book side.
pub fn book(trident: &Trident, key: &APubkey) -> Box<BookSide> {
    load_zc(trident, key)
}

/// The event queue.
pub fn event_queue(trident: &Trident, env: &Env) -> Box<EventQueueAccount> {
    load_zc(trident, &env.keys.event_queue)
}

/// SPL token account balance (bytes 64..72 of the classic layout).
pub fn token_balance(trident: &Trident, key: &APubkey) -> u64 {
    let acc = trident.get_account(&t(key));
    acc.data()
        .get(64..72)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

/// Resting order ids in a trader's `OpenOrders` slots.
pub fn slot_ids(oo: &OpenOrders) -> Vec<u128> {
    oo.state
        .slots
        .iter()
        .filter(|s| s.used())
        .map(|s| s.order_id.get())
        .collect()
}
