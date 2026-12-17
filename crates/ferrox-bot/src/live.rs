//! On-chain venue: real orders on a devnet or localnet market.
//!
//! - **State** comes from one atomic `getMultipleAccounts` read of our
//!   `OpenOrders`, the event queue and both book sides. Holdings are the
//!   `OpenOrders` balances; resting orders are its used slots; the external
//!   top of book is the best leaf on each side that is not ours.
//! - **Settlement.** Maker fills only reach `OpenOrders` when the event
//!   queue is cranked, so before reading, the venue cranks any pending
//!   events itself (permissionless, and it helps every trader).
//! - **Replace** is one transaction: `cancel_all`, then a post-only order
//!   per quote. If a large ladder does not fit in one transaction, the
//!   first transaction carries the cancel and the inner levels; the rest
//!   follow.

use std::sync::Arc;

use anchor_lang::prelude::Pubkey;
use anchor_lang::{AccountDeserialize, Discriminator};
use bytemuck::{Pod, Zeroable};
use ferrox_client::{
    self as client, MarketKeys, OrderTypeArg, PlaceOrderArgs, SelfTradeArg, SideArg,
};
use ferrox_clob::state::{BookSide, EventQueueAccount, Market, OpenOrders};
use ferrox_core::params::MarketParams;
use ferrox_core::units::Side;
use solana_signer::Signer;
use solana_transaction::Transaction;
use tracing::{debug, info, warn};

use crate::exec::{budget, ExecError, Executor};
use crate::mm::{Snapshot, Venue};
use crate::rpc::{ChainRpc, RpcError};
use crate::strategy::{ExternalTop, Quote};
use crate::units::MarketUnits;

/// Largest serialized transaction.
const PACKET_DATA_SIZE: u64 = 1232;
/// Cancel limit (the `OpenOrders` slot count).
const CANCEL_LIMIT: u8 = 32;
/// Events consumed per crank transaction.
const CRANK_LIMIT: usize = 16;

/// Live venue errors.
#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    /// RPC failure.
    #[error(transparent)]
    Rpc(#[from] RpcError),
    /// Transaction failure.
    #[error(transparent)]
    Exec(#[from] ExecError),
    /// An account is missing or malformed.
    #[error("{0}")]
    Account(String),
}

/// Market information read at startup.
#[derive(Clone, Copy, Debug)]
pub struct MarketInfo {
    /// Units.
    pub units: MarketUnits,
    /// Lot, tick and fees.
    pub params: MarketParams,
    /// Account keys.
    pub keys: MarketKeys,
}

/// Reads a market and derives its keys (token programs from mint owners).
pub async fn load_market<R: ChainRpc>(rpc: &R, market: Pubkey) -> Result<MarketInfo, LiveError> {
    let acc = rpc.accounts(&[market]).await?;
    let data = acc
        .data
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| LiveError::Account(format!("market {market} not found")))?;
    let m = Market::try_deserialize(&mut data.as_slice())
        .map_err(|e| LiveError::Account(format!("market {market}: {e}")))?;
    let mints = rpc.accounts(&[m.base_mint, m.quote_mint]).await?;
    let owner = |i: usize| {
        mints
            .owners
            .get(i)
            .copied()
            .flatten()
            .ok_or_else(|| LiveError::Account("mint not found".into()))
    };
    let keys = MarketKeys::derive(
        m.authority,
        m.base_mint,
        m.quote_mint,
        owner(0)?,
        owner(1)?,
        m.bids,
        m.asks,
        m.event_queue,
    );
    if keys.market != market {
        return Err(LiveError::Account(format!(
            "{market} is not the canonical market for its mints"
        )));
    }
    Ok(MarketInfo {
        units: MarketUnits {
            base_lot_size: m.base_lot_size,
            quote_tick_size: m.quote_tick_size,
            base_decimals: m.base_decimals,
            quote_decimals: m.quote_decimals,
        },
        params: m.params(),
        keys,
    })
}

/// Copies a zero-copy account into an aligned heap allocation.
fn load_zc<T: Pod + Zeroable + Discriminator>(data: &[u8]) -> Option<Box<T>> {
    let body = data.strip_prefix(T::DISCRIMINATOR)?;
    if body.len() < core::mem::size_of::<T>() {
        return None;
    }
    let mut out: Box<T> = bytemuck::zeroed_box();
    bytemuck::bytes_of_mut(out.as_mut()).copy_from_slice(&body[..core::mem::size_of::<T>()]);
    Some(out)
}

/// Best price on `side` among orders not in `ours`.
fn external_best(book: &BookSide, side: Side, ours: &[u128]) -> Option<u64> {
    // Bid ids grow with price (and shrink with time), asks shrink with
    // price: the best bid is the largest key, the best ask the smallest.
    let ascending = side == Side::Ask;
    book.tree
        .iter(ascending)
        .map(|(_, leaf)| leaf.key_u128())
        .find(|k| !ours.contains(k))
        .map(|k| u64::try_from(k >> 64).unwrap_or(u64::MAX))
}

/// Our market account, quoting through an [`Executor`].
pub struct LiveVenue<R> {
    rpc: Arc<R>,
    exec: Executor<R>,
    info: MarketInfo,
    owner: Pubkey,
    open_orders: Pubkey,
    next_client_id: u64,
}

impl<R: ChainRpc> LiveVenue<R> {
    /// Venue for the executor's payer, which must already have an
    /// `OpenOrders` account on the market (see `ferrox-bot deposit`).
    pub async fn new(rpc: Arc<R>, exec: Executor<R>, info: MarketInfo) -> Result<Self, LiveError> {
        let owner = exec.payer().pubkey();
        let open_orders = client::open_orders_address(&info.keys.market, &owner);
        let acc = rpc.accounts(&[open_orders]).await?;
        if acc.data.first().is_none_or(Option::is_none) {
            return Err(LiveError::Account(format!(
                "no OpenOrders for {owner} on this market: run `ferrox-bot deposit` first"
            )));
        }
        // Client ids from the clock keep restarts from reusing ids.
        let next_client_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(1))
            << 8;
        Ok(Self {
            rpc,
            exec,
            info,
            owner,
            open_orders,
            next_client_id,
        })
    }

    async fn read(
        &self,
    ) -> Result<
        (
            Box<OpenOrders>,
            Box<EventQueueAccount>,
            Box<BookSide>,
            Box<BookSide>,
        ),
        LiveError,
    > {
        let k = &self.info.keys;
        let acc = self
            .rpc
            .accounts(&[self.open_orders, k.event_queue, k.bids, k.asks])
            .await?;
        let get = |i: usize| {
            acc.data
                .get(i)
                .cloned()
                .flatten()
                .ok_or_else(|| LiveError::Account("account missing".into()))
        };
        let bad = |what: &str| LiveError::Account(format!("{what} is malformed"));
        Ok((
            load_zc::<OpenOrders>(&get(0)?).ok_or_else(|| bad("OpenOrders"))?,
            load_zc::<EventQueueAccount>(&get(1)?).ok_or_else(|| bad("event queue"))?,
            load_zc::<BookSide>(&get(2)?).ok_or_else(|| bad("bids"))?,
            load_zc::<BookSide>(&get(3)?).ok_or_else(|| bad("asks"))?,
        ))
    }

    async fn crank(&self, eq: &EventQueueAccount) -> Result<(), LiveError> {
        let accounts = client::crank_accounts(&eq.queue, CRANK_LIMIT);
        let ix = client::consume_events(
            &self.info.keys,
            &accounts,
            u16::try_from(CRANK_LIMIT).unwrap_or(16),
        );
        let c = self.exec.submit(&[ix], &[]).await?;
        debug!(signature = %c.signature, events = eq.queue.len(), "cranked");
        Ok(())
    }

    fn place_ix(&mut self, q: &Quote) -> anchor_lang::solana_program::instruction::Instruction {
        self.next_client_id += 1;
        let args = PlaceOrderArgs {
            side: match q.side {
                Side::Bid => SideArg::Bid,
                Side::Ask => SideArg::Ask,
            },
            limit_price: q.price.get(),
            max_base_lots: q.lots.get(),
            order_type: OrderTypeArg::PostOnly,
            self_trade: SelfTradeArg::AbortTransaction,
            client_order_id: self.next_client_id,
            max_fills: 1,
        };
        client::place_order(&self.info.keys, &self.owner, args)
    }

    fn fits(&self, ixs: &[anchor_lang::solana_program::instruction::Instruction]) -> bool {
        let mut all = vec![
            budget::set_compute_unit_limit(0),
            budget::set_compute_unit_price(0),
        ];
        all.extend_from_slice(ixs);
        let tx = Transaction::new_with_payer(&all, Some(&self.owner));
        bincode::serialized_size(&tx).is_ok_and(|n| n <= PACKET_DATA_SIZE)
    }
}

impl<R: ChainRpc> Venue for LiveVenue<R> {
    type Error = LiveError;

    async fn snapshot(&mut self) -> Result<Snapshot, LiveError> {
        let mut state = self.read().await?;
        for _ in 0..4 {
            if state.1.queue.is_empty() {
                break;
            }
            if let Err(e) = self.crank(&state.1).await {
                warn!(error = %e, "crank failed");
                break;
            }
            state = self.read().await?;
        }
        let (oo, _, bids, asks) = state;
        let s = &oo.state;
        let mut resting: Vec<u128> = s
            .slots
            .iter()
            .filter(|x| x.used())
            .map(|x| x.order_id.get())
            .collect();
        resting.sort_unstable();
        Ok(Snapshot {
            base_atoms: i128::from(s.base_free) + i128::from(s.base_locked),
            quote_atoms: i128::from(s.quote_free) + i128::from(s.quote_locked),
            top: ExternalTop {
                bid: external_best(&bids, Side::Bid, &resting),
                ask: external_best(&asks, Side::Ask, &resting),
            },
            resting,
        })
    }

    async fn replace(&mut self, quotes: &[Quote]) -> Result<(), LiveError> {
        let mut batches = Vec::new();
        let mut current = vec![client::cancel_all(
            &self.info.keys,
            &self.owner,
            CANCEL_LIMIT,
        )];
        for q in quotes {
            let ix = self.place_ix(q);
            current.push(ix.clone());
            if !self.fits(&current) {
                current.pop();
                batches.push(std::mem::take(&mut current));
                current.push(ix);
            }
        }
        batches.push(current);
        if batches.len() > 1 {
            info!(
                transactions = batches.len(),
                "ladder split across transactions"
            );
        }
        for batch in batches {
            let c = self.exec.submit(&batch, &[]).await?;
            debug!(signature = %c.signature, orders = batch.len(), "quotes placed");
        }
        Ok(())
    }

    async fn cancel_all(&mut self) -> Result<(), LiveError> {
        let ix = client::cancel_all(&self.info.keys, &self.owner, CANCEL_LIMIT);
        self.exec.submit(&[ix], &[]).await?;
        Ok(())
    }
}

/// Creates the payer's `OpenOrders` account if needed and deposits from
/// its token accounts.
pub async fn deposit<R: ChainRpc>(
    rpc: &R,
    exec: &Executor<R>,
    info: &MarketInfo,
    base_account: Pubkey,
    quote_account: Pubkey,
    base_atoms: u64,
    quote_atoms: u64,
) -> Result<(), LiveError> {
    let owner = exec.payer().pubkey();
    let oo = client::open_orders_address(&info.keys.market, &owner);
    let mut ixs = Vec::new();
    if rpc
        .accounts(&[oo])
        .await?
        .data
        .first()
        .is_none_or(Option::is_none)
    {
        ixs.push(client::create_open_orders(&info.keys, &owner, &owner));
    }
    ixs.push(client::deposit(
        &info.keys,
        &owner,
        &base_account,
        &quote_account,
        base_atoms,
        quote_atoms,
    ));
    let c = exec.submit(&ixs, &[]).await?;
    info!(signature = %c.signature, base_atoms, quote_atoms, "deposited");
    Ok(())
}
