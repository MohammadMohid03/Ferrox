//! Shared application state.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use metrics_exporter_prometheus::PrometheusHandle;
use sqlx::PgPool;

use crate::feed::Feed;
use crate::format::Units;

/// State shared by every handler.
#[derive(Clone)]
pub struct AppState {
    /// Database pool (read-only use).
    pub pool: PgPool,
    /// Live trade / book feed.
    pub feed: Arc<Feed>,
    /// Market unit parameters (immutable once a market exists).
    pub markets: Arc<MarketCache>,
    /// Prometheus renderer; `None` in tests.
    pub metrics: Option<PrometheusHandle>,
}

impl AppState {
    /// Creates state around `pool`.
    pub fn new(pool: PgPool, metrics: Option<PrometheusHandle>) -> Self {
        let markets = Arc::new(MarketCache::default());
        Self {
            feed: Arc::new(Feed::new(pool.clone(), markets.clone())),
            pool,
            markets,
            metrics,
        }
    }
}

/// Caches each market's [`Units`]. Market parameters never change after
/// creation, so entries never go stale.
#[derive(Debug, Default)]
pub struct MarketCache {
    units: RwLock<HashMap<String, Arc<Units>>>,
}

impl MarketCache {
    /// Units of `market`, or `None` if the market is not indexed.
    pub async fn units(
        &self,
        pool: &PgPool,
        market: &str,
    ) -> Result<Option<Arc<Units>>, sqlx::Error> {
        if let Some(u) = self.read().get(market) {
            return Ok(Some(u.clone()));
        }
        let row = sqlx::query!(
            r#"SELECT base_lot_size, quote_tick_size, base_decimals, quote_decimals
               FROM markets WHERE address = $1"#,
            market
        )
        .fetch_optional(pool)
        .await?;
        let Some(r) = row else { return Ok(None) };
        let units = Arc::new(Units {
            base_lot_size: r.base_lot_size,
            quote_tick_size: r.quote_tick_size,
            // Decimals are u8 on-chain; the column is SMALLINT.
            base_decimals: u32::try_from(r.base_decimals).unwrap_or(0),
            quote_decimals: u32::try_from(r.quote_decimals).unwrap_or(0),
        });
        self.write().insert(market.to_string(), units.clone());
        Ok(Some(units))
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<String, Arc<Units>>> {
        // A panic while holding the lock cannot leave the map inconsistent
        // (single insert), so a poisoned lock is safe to reuse.
        self.units
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<String, Arc<Units>>> {
        self.units
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
