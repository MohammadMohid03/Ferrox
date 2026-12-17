//! Live trades and book deltas.
//!
//! The indexer runs `pg_notify('ferrox_updates', {"market": ..})` inside
//! every committing transaction. The feed listens on that channel. For each
//! market with WebSocket subscribers it reads the new `fills` and
//! `book_updates` rows (by id, after the last ones it sent) and broadcasts
//! them.
//!
//! Notifications only say *which* market changed. The rows are always read
//! from the database, so a lost notification (listener reconnect) only
//! delays delivery until the next poll. Every active market is also polled
//! periodically, and after every reconnect.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bigdecimal::BigDecimal;
use serde::Serialize;
use sqlx::postgres::PgListener;
use sqlx::PgPool;
use tokio::sync::{broadcast, watch};
use tracing::{debug, warn};

use crate::format::{int, Units};
use crate::state::MarketCache;

/// Postgres channel (must match `ferrox_indexer::store::NOTIFY_CHANNEL`).
pub const CHANNEL: &str = "ferrox_updates";
/// Messages buffered per market before slow subscribers lag.
const BUFFER: usize = 1024;
/// Rows read per poll.
const PAGE: i64 = 1000;

/// What a feed item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A fill.
    Trade,
    /// A price-level change.
    Book,
}

/// A broadcast message, serialized once for all subscribers.
#[derive(Clone, Debug)]
pub struct FeedItem {
    /// Message kind.
    pub kind: Kind,
    /// Row id: `book_updates.id` for book items (the delta sequence number).
    pub seq: i64,
    /// JSON text sent to clients.
    pub json: Arc<str>,
}

/// A trade as sent on the `trades` channel.
#[derive(Debug, Serialize)]
pub struct TradeMessage<'a> {
    /// Always `"trade"`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Market address.
    pub market: &'a str,
    /// Fill id (also the REST `trades` cursor).
    pub id: i64,
    /// Event-queue sequence number.
    pub seq_num: String,
    /// Transaction signature.
    pub signature: String,
    /// Slot.
    pub slot: i64,
    /// Execution time (RFC 3339).
    pub time: String,
    /// Taker side: `buy` or `sell`.
    pub side: &'static str,
    /// Price (quote per base).
    pub price: String,
    /// Price in ticks.
    pub price_ticks: String,
    /// Size (base).
    pub size: String,
    /// Size in lots.
    pub lots: String,
    /// Quote amount exchanged (before fees).
    pub quote_amount: String,
    /// Taker wallet.
    pub taker: String,
    /// Maker wallet (`null` if the maker order predates indexed history).
    pub maker: Option<String>,
}

/// A level change as sent on the `book` channel.
#[derive(Debug, Serialize)]
pub struct BookDeltaMessage<'a> {
    /// Always `"book_delta"`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Market address.
    pub market: &'a str,
    /// Sequence number: strictly increasing per market. Apply a delta only
    /// if it is greater than the snapshot's `seq`.
    pub seq: i64,
    /// `bids` or `asks`.
    pub side: &'static str,
    /// Level price (quote per base).
    pub price: String,
    /// Level price in ticks.
    pub price_ticks: String,
    /// New total size at this level (base); `"0"` removes the level.
    pub size: String,
    /// New total in lots.
    pub lots: String,
}

/// Taker side label.
pub fn taker_side(side: i16) -> &'static str {
    if side == 0 {
        "buy"
    } else {
        "sell"
    }
}

/// Book side label.
pub fn book_side(side: i16) -> &'static str {
    if side == 0 {
        "bids"
    } else {
        "asks"
    }
}

struct MarketChannel {
    tx: broadcast::Sender<FeedItem>,
    last_fill_id: i64,
    last_book_id: i64,
}

/// Fan-out hub, one broadcast channel per subscribed market.
pub struct Feed {
    pool: PgPool,
    markets: Arc<MarketCache>,
    channels: Mutex<HashMap<String, MarketChannel>>,
}

impl Feed {
    /// Creates an idle hub; call [`Feed::run`] to start delivering.
    pub fn new(pool: PgPool, markets: Arc<MarketCache>) -> Self {
        Self {
            pool,
            markets,
            channels: Mutex::new(HashMap::new()),
        }
    }

    fn channels(&self) -> std::sync::MutexGuard<'_, HashMap<String, MarketChannel>> {
        // Map updates are single operations, so a poisoned lock is still
        // consistent.
        self.channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Subscribes to `market`. Items with ids after the moment of
    /// subscription are delivered. Callers take snapshots *after*
    /// subscribing and drop items the snapshot already covers.
    pub async fn subscribe(
        &self,
        market: &str,
    ) -> Result<broadcast::Receiver<FeedItem>, sqlx::Error> {
        if let Some(ch) = self.channels().get(market) {
            return Ok(ch.tx.subscribe());
        }
        let ids = sqlx::query!(
            r#"SELECT
                 (SELECT COALESCE(MAX(id), 0) FROM fills WHERE market = $1) AS "fill!",
                 (SELECT COALESCE(MAX(id), 0) FROM book_updates WHERE market = $1) AS "book!""#,
            market
        )
        .fetch_one(&self.pool)
        .await?;
        let mut channels = self.channels();
        let ch = channels
            .entry(market.to_string())
            .or_insert_with(|| MarketChannel {
                tx: broadcast::channel(BUFFER).0,
                last_fill_id: ids.fill,
                last_book_id: ids.book,
            });
        Ok(ch.tx.subscribe())
    }

    /// Reads and broadcasts `market`'s new rows. Only called from the single
    /// feed task, so polls of one market never overlap.
    async fn poll(&self, market: &str) -> Result<(), sqlx::Error> {
        let (last_fill, last_book) = {
            let mut channels = self.channels();
            let Some(ch) = channels.get(market) else {
                return Ok(());
            };
            if ch.tx.receiver_count() == 0 {
                // Nobody listening: forget the channel; the next subscriber
                // starts from the then-current ids.
                channels.remove(market);
                return Ok(());
            }
            (ch.last_fill_id, ch.last_book_id)
        };
        let Some(units) = self.markets.units(&self.pool, market).await? else {
            return Ok(());
        };

        let fills = sqlx::query!(
            r#"SELECT id, seq_num, signature, slot, ts, taker_side, taker_owner, maker_owner,
                      price, quantity, quote_notional
               FROM fills WHERE market = $1 AND id > $2 ORDER BY id LIMIT $3"#,
            market,
            last_fill,
            PAGE
        )
        .fetch_all(&self.pool)
        .await?;
        let books = sqlx::query!(
            r#"SELECT id, side, price, quantity FROM book_updates
               WHERE market = $1 AND id > $2 ORDER BY id LIMIT $3"#,
            market,
            last_book,
            PAGE
        )
        .fetch_all(&self.pool)
        .await?;

        let mut items = Vec::with_capacity(fills.len() + books.len());
        for f in &fills {
            items.push(item(
                Kind::Trade,
                f.id,
                &TradeMessage {
                    kind: "trade",
                    market,
                    id: f.id,
                    seq_num: int(&f.seq_num),
                    signature: f.signature.clone(),
                    slot: f.slot,
                    time: f.ts.to_rfc3339(),
                    side: taker_side(f.taker_side),
                    price: units.price(&f.price),
                    price_ticks: int(&f.price),
                    size: units.size(&f.quantity),
                    lots: int(&f.quantity),
                    quote_amount: units.quote(&f.quote_notional),
                    taker: f.taker_owner.clone(),
                    maker: f.maker_owner.clone(),
                },
            ));
        }
        for b in &books {
            items.push(book_item(
                market,
                &units,
                b.id,
                b.side,
                &b.price,
                &b.quantity,
            ));
        }

        let more = fills.len() as i64 == PAGE || books.len() as i64 == PAGE;
        {
            let mut channels = self.channels();
            let Some(ch) = channels.get_mut(market) else {
                return Ok(());
            };
            if let Some(f) = fills.last() {
                ch.last_fill_id = ch.last_fill_id.max(f.id);
            }
            if let Some(b) = books.last() {
                ch.last_book_id = ch.last_book_id.max(b.id);
            }
            for it in items {
                // An error only means every receiver has gone.
                let _ = ch.tx.send(it);
            }
        }
        if more {
            debug!(market, "more rows pending; polling again");
            Box::pin(self.poll(market)).await?;
        }
        Ok(())
    }

    async fn poll_all(&self) {
        let markets: Vec<String> = self.channels().keys().cloned().collect();
        for m in markets {
            if let Err(e) = self.poll(&m).await {
                warn!(market = %m, error = %e, "feed poll failed");
            }
        }
    }

    /// Delivers updates until shutdown.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut listener: Option<PgListener> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            if listener.is_none() {
                match connect_listener(&self.pool).await {
                    Ok(l) => {
                        listener = Some(l);
                        // Anything committed while disconnected.
                        self.poll_all().await;
                    }
                    Err(e) => {
                        warn!(error = %e, "feed listener connect failed");
                        tokio::select! {
                            () = tokio::time::sleep(Duration::from_secs(2)) => continue,
                            _ = shutdown.changed() => return,
                        }
                    }
                }
            }
            let Some(l) = listener.as_mut() else { continue };
            tokio::select! {
                n = l.try_recv() => match n {
                    Ok(Some(n)) => {
                        match serde_json::from_str::<serde_json::Value>(n.payload()) {
                            Ok(v) => match v.get("market").and_then(|m| m.as_str()) {
                                Some(market) => {
                                    if let Err(e) = self.poll(market).await {
                                        warn!(market, error = %e, "feed poll failed");
                                    }
                                }
                                None => warn!(payload = n.payload(), "notification without market"),
                            },
                            Err(e) => warn!(error = %e, "bad notification payload"),
                        }
                    }
                    // Connection lost; sqlx reconnects on the next call.
                    // Notifications in between are gone, so poll everything.
                    Ok(None) => self.poll_all().await,
                    Err(e) => {
                        warn!(error = %e, "feed listener failed");
                        listener = None;
                    }
                },
                _ = tick.tick() => self.poll_all().await,
                _ = shutdown.changed() => return,
            }
        }
    }
}

async fn connect_listener(pool: &PgPool) -> Result<PgListener, sqlx::Error> {
    let mut l = PgListener::connect_with(pool).await?;
    l.listen(CHANNEL).await?;
    Ok(l)
}

fn item<T: Serialize>(kind: Kind, seq: i64, msg: &T) -> FeedItem {
    // Serializing these plain structs cannot fail.
    let json = serde_json::to_string(msg).unwrap_or_default();
    FeedItem {
        kind,
        seq,
        json: json.into(),
    }
}

/// Builds a book delta item.
pub fn book_item(
    market: &str,
    units: &Units,
    id: i64,
    side: i16,
    price: &BigDecimal,
    quantity: &BigDecimal,
) -> FeedItem {
    item(
        Kind::Book,
        id,
        &BookDeltaMessage {
            kind: "book_delta",
            market,
            seq: id,
            side: book_side(side),
            price: units.price(price),
            price_ticks: int(price),
            size: units.size(quantity),
            lots: int(quantity),
        },
    )
}
