//! # ferrox-client
//!
//! Rust SDK for the Ferrox CLOB program: deterministic addresses (PDAs) and
//! typed instruction builders. It produces plain [`Instruction`]s, so it
//! works with any transport (RPC client, LiteSVM, bankrun, a bot's
//! transaction pipeline).

#![deny(missing_docs)]

pub mod events;

use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::pubkey::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use ferrox_clob::accounts as ix_accounts;
use ferrox_clob::instruction as ix_data;
use ferrox_clob::state::{
    BookSide, EventQueueAccount, BASE_VAULT_SEED, MARKET_AUTHORITY_SEED, MARKET_SEED,
    OPEN_ORDERS_SEED, QUOTE_VAULT_SEED,
};

pub use ferrox_clob::instructions::{
    InitializeMarketArgs, OrderTypeArg, PlaceOrderArgs, SelfTradeArg, SideArg,
};
pub use ferrox_clob::ID as PROGRAM_ID;

/// Address of the market for a pair and authority.
#[must_use]
pub fn market_address(base_mint: &Pubkey, quote_mint: &Pubkey, authority: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[
            MARKET_SEED,
            base_mint.as_ref(),
            quote_mint.as_ref(),
            authority.as_ref(),
        ],
        &PROGRAM_ID,
    )
    .0
}

/// Address of the PDA that owns a market's vaults.
#[must_use]
pub fn market_authority_address(market: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[MARKET_AUTHORITY_SEED, market.as_ref()], &PROGRAM_ID).0
}

/// Address of a market's base vault.
#[must_use]
pub fn base_vault_address(market: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[BASE_VAULT_SEED, market.as_ref()], &PROGRAM_ID).0
}

/// Address of a market's quote vault.
#[must_use]
pub fn quote_vault_address(market: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[QUOTE_VAULT_SEED, market.as_ref()], &PROGRAM_ID).0
}

/// Address of `owner`'s open-orders account on `market`.
#[must_use]
pub fn open_orders_address(market: &Pubkey, owner: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[OPEN_ORDERS_SEED, market.as_ref(), owner.as_ref()],
        &PROGRAM_ID,
    )
    .0
}

/// The event-authority PDA that signs the program's self-CPI events.
///
/// Instructions that emit indexed events (`initialize_market`,
/// `place_order`, the cancels) take it, followed by the program itself.
#[must_use]
pub fn event_authority_address() -> Pubkey {
    Pubkey::find_program_address(&[ferrox_clob::events::EVENT_AUTHORITY_SEED], &PROGRAM_ID).0
}

/// Every address belonging to one market.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketKeys {
    /// Market account.
    pub market: Pubkey,
    /// Vault authority PDA.
    pub market_authority: Pubkey,
    /// Market admin.
    pub authority: Pubkey,
    /// Base mint.
    pub base_mint: Pubkey,
    /// Quote mint.
    pub quote_mint: Pubkey,
    /// Base vault.
    pub base_vault: Pubkey,
    /// Quote vault.
    pub quote_vault: Pubkey,
    /// Bid side (keypair account).
    pub bids: Pubkey,
    /// Ask side (keypair account).
    pub asks: Pubkey,
    /// Event queue (keypair account).
    pub event_queue: Pubkey,
    /// Token program of the base mint.
    pub base_token_program: Pubkey,
    /// Token program of the quote mint.
    pub quote_token_program: Pubkey,
}

impl MarketKeys {
    /// Derives all PDAs given the mints, authority and the three
    /// client-allocated accounts.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn derive(
        authority: Pubkey,
        base_mint: Pubkey,
        quote_mint: Pubkey,
        base_token_program: Pubkey,
        quote_token_program: Pubkey,
        bids: Pubkey,
        asks: Pubkey,
        event_queue: Pubkey,
    ) -> Self {
        let market = market_address(&base_mint, &quote_mint, &authority);
        Self {
            market,
            market_authority: market_authority_address(&market),
            authority,
            base_mint,
            quote_mint,
            base_vault: base_vault_address(&market),
            quote_vault: quote_vault_address(&market),
            bids,
            asks,
            event_queue,
            base_token_program,
            quote_token_program,
        }
    }

    /// `owner`'s open-orders address on this market.
    #[must_use]
    pub fn open_orders(&self, owner: &Pubkey) -> Pubkey {
        open_orders_address(&self.market, owner)
    }

    fn tokens(&self) -> ix_accounts::MarketTokens {
        ix_accounts::MarketTokens {
            market: self.market,
            market_authority: self.market_authority,
            base_mint: self.base_mint,
            quote_mint: self.quote_mint,
            base_vault: self.base_vault,
            quote_vault: self.quote_vault,
            base_token_program: self.base_token_program,
            quote_token_program: self.quote_token_program,
        }
    }
}

fn build(accounts: &impl ToAccountMetas, data: &impl InstructionData) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: accounts.to_account_metas(None),
        data: data.data(),
    }
}

/// Account sizes the client must allocate before `initialize_market`.
#[must_use]
pub const fn book_side_space() -> usize {
    BookSide::SPACE
}

/// Size of the event queue account.
#[must_use]
pub const fn event_queue_space() -> usize {
    EventQueueAccount::SPACE
}

/// `system_program::create_account` for a program-owned account of `space`
/// bytes (book sides and event queue).
#[must_use]
pub fn create_program_account(
    payer: &Pubkey,
    account: &Pubkey,
    lamports: u64,
    space: usize,
) -> Instruction {
    let space = u64::try_from(space).unwrap_or(u64::MAX);
    let mut data = Vec::with_capacity(52);
    data.extend_from_slice(&0u32.to_le_bytes()); // SystemInstruction::CreateAccount
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&space.to_le_bytes());
    data.extend_from_slice(PROGRAM_ID.as_ref());
    Instruction {
        program_id: system_program::ID,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*account, true),
        ],
        data,
    }
}

/// `initialize_market`. `payer` and `authority` must sign.
#[must_use]
pub fn initialize_market(
    keys: &MarketKeys,
    payer: &Pubkey,
    args: InitializeMarketArgs,
) -> Instruction {
    build(
        &ix_accounts::InitializeMarket {
            payer: *payer,
            authority: keys.authority,
            market: keys.market,
            market_authority: keys.market_authority,
            bids: keys.bids,
            asks: keys.asks,
            event_queue: keys.event_queue,
            base_mint: keys.base_mint,
            quote_mint: keys.quote_mint,
            base_vault: keys.base_vault,
            quote_vault: keys.quote_vault,
            base_token_program: keys.base_token_program,
            quote_token_program: keys.quote_token_program,
            system_program: system_program::ID,
            event_authority: event_authority_address(),
            program: PROGRAM_ID,
        },
        &ix_data::InitializeMarket { args },
    )
}

/// `create_open_orders` for `owner`.
#[must_use]
pub fn create_open_orders(keys: &MarketKeys, payer: &Pubkey, owner: &Pubkey) -> Instruction {
    build(
        &ix_accounts::CreateOpenOrders {
            payer: *payer,
            owner: *owner,
            market: keys.market,
            open_orders: keys.open_orders(owner),
            system_program: system_program::ID,
        },
        &ix_data::CreateOpenOrders {},
    )
}

/// `deposit` from the owner's token accounts.
#[must_use]
pub fn deposit(
    keys: &MarketKeys,
    owner: &Pubkey,
    user_base: &Pubkey,
    user_quote: &Pubkey,
    base_amount: u64,
    quote_amount: u64,
) -> Instruction {
    build(
        &ix_accounts::Deposit {
            owner: *owner,
            tokens: keys.tokens(),
            open_orders: keys.open_orders(owner),
            user_base: *user_base,
            user_quote: *user_quote,
        },
        &ix_data::Deposit {
            base_amount,
            quote_amount,
        },
    )
}

/// `withdraw` to any token accounts.
#[must_use]
pub fn withdraw(
    keys: &MarketKeys,
    owner: &Pubkey,
    destination_base: &Pubkey,
    destination_quote: &Pubkey,
    base_amount: u64,
    quote_amount: u64,
) -> Instruction {
    build(
        &ix_accounts::Withdraw {
            owner: *owner,
            tokens: keys.tokens(),
            open_orders: keys.open_orders(owner),
            destination_base: *destination_base,
            destination_quote: *destination_quote,
        },
        &ix_data::Withdraw {
            base_amount,
            quote_amount,
        },
    )
}

/// Permissionless `settle_funds` for `owner`.
#[must_use]
pub fn settle_funds(
    keys: &MarketKeys,
    owner: &Pubkey,
    owner_base: &Pubkey,
    owner_quote: &Pubkey,
) -> Instruction {
    build(
        &ix_accounts::SettleFunds {
            tokens: keys.tokens(),
            owner: *owner,
            open_orders: keys.open_orders(owner),
            owner_base: *owner_base,
            owner_quote: *owner_quote,
        },
        &ix_data::SettleFunds {},
    )
}

/// `place_order`.
#[must_use]
pub fn place_order(keys: &MarketKeys, owner: &Pubkey, args: PlaceOrderArgs) -> Instruction {
    build(
        &ix_accounts::PlaceOrder {
            owner: *owner,
            market: keys.market,
            open_orders: keys.open_orders(owner),
            bids: keys.bids,
            asks: keys.asks,
            event_queue: keys.event_queue,
            event_authority: event_authority_address(),
            program: PROGRAM_ID,
        },
        &ix_data::PlaceOrder { args },
    )
}

fn cancel_accounts(keys: &MarketKeys, owner: &Pubkey) -> ix_accounts::CancelOrder {
    ix_accounts::CancelOrder {
        owner: *owner,
        market: keys.market,
        open_orders: keys.open_orders(owner),
        bids: keys.bids,
        asks: keys.asks,
        event_authority: event_authority_address(),
        program: PROGRAM_ID,
    }
}

/// `cancel_order` by order id.
#[must_use]
pub fn cancel_order(keys: &MarketKeys, owner: &Pubkey, order_id: u128) -> Instruction {
    build(
        &cancel_accounts(keys, owner),
        &ix_data::CancelOrder { order_id },
    )
}

/// `cancel_order_by_client_id`.
#[must_use]
pub fn cancel_order_by_client_id(
    keys: &MarketKeys,
    owner: &Pubkey,
    client_order_id: u64,
) -> Instruction {
    build(
        &cancel_accounts(keys, owner),
        &ix_data::CancelOrderByClientId { client_order_id },
    )
}

/// `cancel_all`, cancelling at most `limit` orders.
#[must_use]
pub fn cancel_all(keys: &MarketKeys, owner: &Pubkey, limit: u8) -> Instruction {
    build(&cancel_accounts(keys, owner), &ix_data::CancelAll { limit })
}

/// `consume_events`, passing `open_orders` as writable remaining accounts.
#[must_use]
pub fn consume_events(keys: &MarketKeys, open_orders: &[Pubkey], limit: u16) -> Instruction {
    let mut ix = build(
        &ix_accounts::ConsumeEvents {
            market: keys.market,
            event_queue: keys.event_queue,
        },
        &ix_data::ConsumeEvents { limit },
    );
    ix.accounts
        .extend(open_orders.iter().map(|k| AccountMeta::new(*k, false)));
    ix
}

/// `collect_fees` to `destination` (a quote token account).
#[must_use]
pub fn collect_fees(keys: &MarketKeys, destination: &Pubkey) -> Instruction {
    build(
        &ix_accounts::CollectFees {
            authority: keys.authority,
            market: keys.market,
            market_authority: keys.market_authority,
            quote_mint: keys.quote_mint,
            quote_vault: keys.quote_vault,
            destination: *destination,
            quote_token_program: keys.quote_token_program,
        },
        &ix_data::CollectFees {},
    )
}

/// Decodes the open-orders account addresses the next `limit` queued events
/// need, deduplicated, in first-use order. Feed the result to
/// [`consume_events`].
#[must_use]
pub fn crank_accounts(queue: &ferrox_core::events::EventQueue, limit: usize) -> Vec<Pubkey> {
    let mut out: Vec<Pubkey> = Vec::new();
    for ev in queue.iter().take(limit) {
        if let Ok(owner) = ev.affected_owner() {
            let key = Pubkey::new_from_array(owner);
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
    out
}
