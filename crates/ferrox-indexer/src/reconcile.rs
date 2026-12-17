//! Cross-checks the indexed order book against the on-chain book accounts.
//!
//! The indexer builds the book purely from events. This task periodically
//! reads the market's `BookSide` accounts, decodes them with the same
//! `ferrox-core` code the program uses, and compares every resting order
//! (id and quantity) with the open rows in `orders`.
//!
//! The two snapshots are not taken at exactly the same slot, so a
//! difference can be a transaction caught in between. A mismatch is only
//! reported (gauge + warning) when the same order differs in two
//! consecutive checks. A persistent mismatch means an indexer bug or a gap
//! in the indexed history.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use anchor_lang::Discriminator;
use bigdecimal::BigDecimal;
use ferrox_clob::state::BookSide;
use sqlx::PgPool;
use tokio::sync::watch;
use tracing::{debug, warn};

use crate::source::ChainSource;
use crate::telemetry;

/// order id → resting lots.
type Book = BTreeMap<u128, u64>;

/// Decodes a `BookSide` account into its resting orders.
pub fn decode_book_side(data: &[u8]) -> Option<Book> {
    let (disc, body) = data.split_at_checked(BookSide::DISCRIMINATOR.len())?;
    if disc != BookSide::DISCRIMINATOR || body.len() != core::mem::size_of::<BookSide>() {
        return None;
    }
    // Copy into an aligned heap allocation: RPC buffers carry no alignment
    // guarantee, and the account is ~80 KB (too big for the stack).
    let mut side: Box<BookSide> = bytemuck::zeroed_box();
    bytemuck::bytes_of_mut(side.as_mut()).copy_from_slice(body);
    side.tree.check_invariants().ok()?;
    Some(
        side.tree
            .iter(true)
            .map(|(_, leaf)| (leaf.key_u128(), leaf.quantity))
            .collect(),
    )
}

/// Orders whose quantity differs between the two books (missing on one
/// side counts as quantity 0).
pub fn diff(chain: &Book, indexed: &Book) -> BTreeSet<u128> {
    chain
        .keys()
        .chain(indexed.keys())
        .filter(|id| chain.get(id) != indexed.get(id))
        .copied()
        .collect()
}

async fn indexed_book(pool: &PgPool, market: &str) -> anyhow::Result<Book> {
    let rows = sqlx::query!(
        r#"SELECT order_id AS "order_id!", remaining_lots
           FROM orders WHERE market = $1 AND status = 'open' AND order_id IS NOT NULL"#,
        market
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|r| {
            let id = u128::from_str(&big_to_int(&r.order_id))?;
            let lots = u64::from_str(&big_to_int(&r.remaining_lots))?;
            Ok((id, lots))
        })
        .collect()
}

fn big_to_int(v: &BigDecimal) -> String {
    v.with_scale(0).to_string()
}

/// Runs one check for every market; returns mismatched order ids by market.
async fn check<S: ChainSource>(
    source: &S,
    pool: &PgPool,
) -> anyhow::Result<HashMap<String, BTreeSet<u128>>> {
    let markets = sqlx::query!("SELECT address, bids, asks FROM markets")
        .fetch_all(pool)
        .await?;
    let mut out = HashMap::new();
    for m in markets {
        let keys = [Pubkey::from_str(&m.bids)?, Pubkey::from_str(&m.asks)?];
        let accounts = source.accounts(&keys).await?;
        let mut chain = Book::new();
        for data in &accounts.data {
            let book = data
                .as_deref()
                .and_then(decode_book_side)
                .ok_or_else(|| anyhow::anyhow!("market {}: unreadable book account", m.address))?;
            chain.extend(book);
        }
        let indexed = indexed_book(pool, &m.address).await?;
        debug!(market = %m.address, slot = accounts.slot, chain = chain.len(), indexed = indexed.len(), "reconciled");
        out.insert(m.address, diff(&chain, &indexed));
    }
    Ok(out)
}

/// Runs checks every `interval` until shutdown.
pub async fn run<S: ChainSource>(
    source: Arc<S>,
    pool: PgPool,
    interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut previous: HashMap<String, BTreeSet<u128>> = HashMap::new();
    let mut tick = tokio::time::interval(interval);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = shutdown.changed() => return,
        }
        match check(source.as_ref(), &pool).await {
            Ok(current) => {
                for (market, ids) in &current {
                    let persistent: BTreeSet<u128> = previous
                        .get(market)
                        .map(|prev| prev.intersection(ids).copied().collect())
                        .unwrap_or_default();
                    metrics::gauge!(telemetry::BOOK_MISMATCHES, "market" => market.clone())
                        .set(persistent.len() as f64);
                    if !persistent.is_empty() {
                        warn!(%market, orders = ?persistent, "indexed book differs from chain");
                    }
                }
                previous = current;
            }
            Err(e) => warn!(error = %e, "book reconciliation failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrox_core::critbit::LeafNode;

    #[test]
    fn diff_reports_missing_and_changed() {
        let chain: Book = [(1, 10), (2, 5), (3, 7)].into();
        let indexed: Book = [(1, 10), (2, 4), (4, 1)].into();
        assert_eq!(diff(&chain, &indexed), [2, 3, 4].into());
        assert!(diff(&chain, &chain).is_empty());
    }

    #[test]
    fn decodes_a_book_side_account() {
        let mut side: Box<BookSide> = bytemuck::zeroed_box();
        for (key, qty) in [(5u128 << 64 | 1, 10u64), (7u128 << 64 | 2, 3)] {
            side.tree
                .insert(LeafNode::new(key, [1; 32], qty, 0, 0))
                .unwrap();
        }
        let mut data = BookSide::DISCRIMINATOR.to_vec();
        data.extend_from_slice(bytemuck::bytes_of(side.as_ref()));
        let book = decode_book_side(&data).unwrap();
        assert_eq!(book, [(5u128 << 64 | 1, 10), (7u128 << 64 | 2, 3)].into());
        // Wrong discriminator or size is rejected.
        data[0] ^= 1;
        assert!(decode_book_side(&data).is_none());
        assert!(decode_book_side(&data[..100]).is_none());
    }
}
