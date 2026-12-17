//! Client for the Ferrox API (Phase 2): order book and trades, using the
//! exact integer fields (`price_ticks`, `lots`), never the decimal strings.

use serde::Deserialize;

/// API failures.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Transport or HTTP status error.
    #[error("ferrox api: {0}")]
    Http(#[from] reqwest::Error),
    /// A field that should be an integer is not.
    #[error("ferrox api: bad integer field {0:?}")]
    BadInt(String),
}

/// One book level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// Price in ticks.
    pub ticks: u64,
    /// Total lots.
    pub lots: u64,
}

/// Aggregated book, best levels first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    /// Bids, highest first.
    pub bids: Vec<Level>,
    /// Asks, lowest first.
    pub asks: Vec<Level>,
}

impl Book {
    /// Best bid in ticks.
    pub fn best_bid(&self) -> Option<u64> {
        self.bids.first().map(|l| l.ticks)
    }

    /// Best ask in ticks.
    pub fn best_ask(&self) -> Option<u64> {
        self.asks.first().map(|l| l.ticks)
    }
}

/// A trade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trade {
    /// Fill id (increasing).
    pub id: i64,
    /// Whether the taker bought.
    pub taker_buy: bool,
    /// Price in ticks.
    pub ticks: u64,
    /// Lots.
    pub lots: u64,
}

#[derive(Deserialize)]
struct RawLevel {
    price_ticks: String,
    lots: String,
}

#[derive(Deserialize)]
struct RawBook {
    bids: Vec<RawLevel>,
    asks: Vec<RawLevel>,
}

#[derive(Deserialize)]
struct RawTrade {
    id: i64,
    side: String,
    price_ticks: String,
    lots: String,
}

#[derive(Deserialize)]
struct RawTrades {
    data: Vec<RawTrade>,
}

fn int(s: &str) -> Result<u64, ApiError> {
    s.parse().map_err(|_| ApiError::BadInt(s.to_string()))
}

/// Ferrox API client for one market.
#[derive(Clone, Debug)]
pub struct FerroxApi {
    http: reqwest::Client,
    base: String,
    market: String,
}

impl FerroxApi {
    /// Client for `market` at `base` (e.g. `http://127.0.0.1:8080`).
    pub fn new(http: reqwest::Client, base: &str, market: &str) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            market: market.to_string(),
        }
    }

    /// Book snapshot, `depth` levels per side.
    pub async fn book(&self, depth: u32) -> Result<Book, ApiError> {
        let url = format!(
            "{}/markets/{}/orderbook?depth={depth}",
            self.base, self.market
        );
        let raw: RawBook = self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let levels = |v: Vec<RawLevel>| -> Result<Vec<Level>, ApiError> {
            v.into_iter()
                .map(|l| {
                    Ok(Level {
                        ticks: int(&l.price_ticks)?,
                        lots: int(&l.lots)?,
                    })
                })
                .collect()
        };
        Ok(Book {
            bids: levels(raw.bids)?,
            asks: levels(raw.asks)?,
        })
    }

    /// Trades with id greater than `after`, oldest first (at most 1000).
    pub async fn trades_after(&self, after: i64) -> Result<Vec<Trade>, ApiError> {
        let url = format!("{}/markets/{}/trades?limit=1000", self.base, self.market);
        let raw: RawTrades = self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let mut out = raw
            .data
            .into_iter()
            .filter(|t| t.id > after)
            .map(|t| {
                Ok(Trade {
                    id: t.id,
                    taker_buy: t.side == "buy",
                    ticks: int(&t.price_ticks)?,
                    lots: int(&t.lots)?,
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        out.sort_by_key(|t| t.id);
        Ok(out)
    }

    /// Id of the newest trade (0 if none).
    pub async fn latest_trade_id(&self) -> Result<i64, ApiError> {
        let url = format!("{}/markets/{}/trades?limit=1", self.base, self.market);
        let raw: RawTrades = self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(raw.data.first().map_or(0, |t| t.id))
    }
}
