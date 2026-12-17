//! Paper venue: the market maker's quotes are simulated against the real
//! Ferrox market data from the API. No keypair, no transactions.
//!
//! **Fill model** (deliberately conservative): a virtual quote fills only
//! when a real trade prints *strictly through* its price (a taker buying
//! above our ask, or selling below our bid), because at an equal price we
//! would be queued behind existing orders. Fills execute at our price, up
//! to the trade's size, best level first, and pay the market's maker fee
//! (rounded up, as on-chain). Our quotes are not on the real book, so the
//! whole book counts as external.

use ferrox_core::params::MarketParams;
use ferrox_core::units::{BaseLots, Side};
use tracing::info;

use crate::api::{ApiError, FerroxApi, Trade};
use crate::mm::{Snapshot, Venue};
use crate::strategy::{ExternalTop, Quote};

/// A resting virtual order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaperOrder {
    /// Virtual id.
    pub id: u128,
    /// Quote.
    pub quote: Quote,
    /// Lots not yet filled.
    pub remaining: u64,
}

/// A simulated fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaperFill {
    /// Our side.
    pub side: Side,
    /// Our price.
    pub ticks: u64,
    /// Lots.
    pub lots: u64,
    /// Maker fee paid (quote atoms).
    pub fee: u64,
}

/// Virtual account state; the matching logic, separate from I/O.
#[derive(Clone, Debug)]
pub struct PaperBook {
    params: MarketParams,
    /// Base atoms held.
    pub base_atoms: i128,
    /// Quote atoms held.
    pub quote_atoms: i128,
    /// Resting virtual orders.
    pub orders: Vec<PaperOrder>,
    next_id: u128,
}

impl PaperBook {
    /// Starts with the given balances.
    pub fn new(params: MarketParams, base_atoms: i128, quote_atoms: i128) -> Self {
        Self {
            params,
            base_atoms,
            quote_atoms,
            orders: Vec::new(),
            next_id: 1,
        }
    }

    /// Replaces all virtual orders.
    pub fn replace(&mut self, quotes: &[Quote]) {
        self.orders = quotes
            .iter()
            .map(|&quote| {
                self.next_id += 1;
                PaperOrder {
                    id: self.next_id,
                    quote,
                    remaining: quote.lots.get(),
                }
            })
            .collect();
    }

    /// Applies one real trade; returns our fills.
    pub fn on_trade(&mut self, t: &Trade) -> Vec<PaperFill> {
        // A taker buy lifts asks priced strictly below the print; a taker
        // sell hits bids strictly above it.
        let our_side = if t.taker_buy { Side::Ask } else { Side::Bid };
        let mut idx: Vec<usize> = (0..self.orders.len())
            .filter(|&i| {
                let o = &self.orders[i];
                o.quote.side == our_side
                    && o.remaining > 0
                    && match our_side {
                        Side::Ask => o.quote.price.get() < t.ticks,
                        Side::Bid => o.quote.price.get() > t.ticks,
                    }
            })
            .collect();
        // Best first: lowest ask, highest bid.
        idx.sort_by_key(|&i| {
            let p = self.orders[i].quote.price.get();
            if our_side == Side::Ask {
                p
            } else {
                u64::MAX - p
            }
        });
        let mut left = t.lots;
        let mut fills = Vec::new();
        for i in idx {
            if left == 0 {
                break;
            }
            let o = &mut self.orders[i];
            let lots = o.remaining.min(left);
            o.remaining -= lots;
            left -= lots;
            let notional = self
                .params
                .quote_notional(o.quote.price, BaseLots(lots))
                .unwrap_or(0);
            let fee = self.params.maker_fee(notional).unwrap_or(0);
            let base = i128::from(lots) * i128::from(self.params.base_lot_size);
            match our_side {
                Side::Bid => {
                    self.base_atoms += base;
                    self.quote_atoms -= i128::from(notional) + i128::from(fee);
                }
                Side::Ask => {
                    self.base_atoms -= base;
                    self.quote_atoms += i128::from(notional) - i128::from(fee);
                }
            }
            fills.push(PaperFill {
                side: our_side,
                ticks: o.quote.price.get(),
                lots,
                fee,
            });
        }
        self.orders.retain(|o| o.remaining > 0);
        fills
    }

    /// Resting virtual order ids (sorted).
    pub fn resting(&self) -> Vec<u128> {
        let mut ids: Vec<u128> = self.orders.iter().map(|o| o.id).collect();
        ids.sort_unstable();
        ids
    }
}

/// Paper venue over the Ferrox API.
pub struct PaperVenue {
    api: FerroxApi,
    book: PaperBook,
    last_trade: i64,
}

impl PaperVenue {
    /// Starts after the newest existing trade.
    pub async fn new(api: FerroxApi, book: PaperBook) -> Result<Self, ApiError> {
        let last_trade = api.latest_trade_id().await?;
        Ok(Self {
            api,
            book,
            last_trade,
        })
    }

    /// The virtual account.
    pub fn book(&self) -> &PaperBook {
        &self.book
    }
}

impl Venue for PaperVenue {
    type Error = ApiError;

    async fn snapshot(&mut self) -> Result<Snapshot, ApiError> {
        for t in self.api.trades_after(self.last_trade).await? {
            self.last_trade = self.last_trade.max(t.id);
            for f in self.book.on_trade(&t) {
                info!(side = ?f.side, ticks = f.ticks, lots = f.lots, fee = f.fee, trade = t.id, "paper fill");
            }
        }
        let book = self.api.book(1).await?;
        Ok(Snapshot {
            base_atoms: self.book.base_atoms,
            quote_atoms: self.book.quote_atoms,
            resting: self.book.resting(),
            top: ExternalTop {
                bid: book.best_bid(),
                ask: book.best_ask(),
            },
        })
    }

    async fn replace(&mut self, quotes: &[Quote]) -> Result<(), ApiError> {
        self.book.replace(quotes);
        Ok(())
    }

    async fn cancel_all(&mut self) -> Result<(), ApiError> {
        self.book.replace(&[]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrox_core::units::PriceTicks;

    fn params() -> MarketParams {
        MarketParams {
            base_lot_size: 1_000_000,
            quote_tick_size: 1,
            taker_fee_bps: 20,
            maker_fee_bps: 10,
        }
    }

    fn q(side: Side, price: u64, lots: u64) -> Quote {
        Quote {
            side,
            price: PriceTicks::new(price).unwrap(),
            lots: BaseLots(lots),
        }
    }

    fn trade(taker_buy: bool, ticks: u64, lots: u64) -> Trade {
        Trade {
            id: 1,
            taker_buy,
            ticks,
            lots,
        }
    }

    #[test]
    fn fills_only_strictly_through_best_first() {
        let mut b = PaperBook::new(params(), 10_000_000_000, 1_000_000_000);
        b.replace(&[
            q(Side::Bid, 990, 10),
            q(Side::Bid, 980, 10),
            q(Side::Ask, 1_010, 10),
            q(Side::Ask, 1_020, 10),
        ]);
        // A sell at exactly our bid: queued behind others, no fill.
        assert!(b.on_trade(&trade(false, 990, 5)).is_empty());
        // A sell at 975 goes through both bids: 990 first.
        let f = b.on_trade(&trade(false, 975, 15));
        assert_eq!(
            f.iter().map(|f| (f.ticks, f.lots)).collect::<Vec<_>>(),
            [(990, 10), (980, 5)]
        );
        // Bought 15 lots for 9_900 + 4_900 = 14_800 atoms + fees 10 + 5.
        assert_eq!(b.base_atoms, 10_015_000_000);
        assert_eq!(b.quote_atoms, 1_000_000_000 - 14_800 - 15);
        assert_eq!(
            b.orders.len(),
            3,
            "the 990 bid is gone, the 980 bid has 5 left"
        );
        // A buy at 1_015 lifts only the 1_010 ask.
        let f = b.on_trade(&trade(true, 1_015, 50));
        assert_eq!(
            f.iter().map(|f| (f.ticks, f.lots)).collect::<Vec<_>>(),
            [(1_010, 10)]
        );
        assert_eq!(b.base_atoms, 10_005_000_000);
    }

    #[test]
    fn replace_resets_orders() {
        let mut b = PaperBook::new(params(), 0, 0);
        b.replace(&[q(Side::Bid, 990, 10)]);
        let first = b.resting();
        b.replace(&[q(Side::Bid, 990, 10)]);
        assert_ne!(b.resting(), first, "new quotes get new ids");
        b.replace(&[]);
        assert!(b.resting().is_empty());
    }
}
