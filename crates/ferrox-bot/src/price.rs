//! Reference price sources.
//!
//! - [`PythSource`]: a Pyth pull-oracle `PriceUpdateV2` account read over
//!   RPC (default: SOL/USD on devnet), with staleness and confidence checks.
//! - [`FixedSource`]: a constant, for offline runs.
//! - [`FerroxMidSource`]: the Ferrox book's own mid, from the API.
//!
//! A source that cannot produce a trustworthy price returns an error, and
//! the market maker pulls its quotes rather than quote on stale data.

use std::future::Future;
use std::time::{SystemTime, UNIX_EPOCH};

use anchor_lang::prelude::Pubkey;

use crate::api::{ApiError, FerroxApi};
use crate::rpc::{ChainRpc, RpcError};
use crate::units::{MarketUnits, MicroTicks, UnitError, MICRO};

/// A reference price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefPrice {
    /// Price in micro-ticks of the traded market.
    pub mid: MicroTicks,
    /// Confidence interval half-width, in basis points of the price.
    pub conf_bps: u64,
    /// Age in seconds when read.
    pub age_secs: u64,
}

/// Why no price is available.
#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    /// RPC failure.
    #[error(transparent)]
    Rpc(#[from] RpcError),
    /// API failure.
    #[error(transparent)]
    Api(#[from] ApiError),
    /// Account missing or not a `PriceUpdateV2`.
    #[error("pyth account: {0}")]
    BadAccount(&'static str),
    /// Too old.
    #[error("price is {age}s old (max {max}s)")]
    Stale {
        /// Age.
        age: u64,
        /// Limit.
        max: u64,
    },
    /// Confidence interval too wide.
    #[error("confidence {conf_bps} bps exceeds {max} bps")]
    Uncertain {
        /// Width.
        conf_bps: u64,
        /// Limit.
        max: u64,
    },
    /// Not convertible to the market's units.
    #[error(transparent)]
    Units(#[from] UnitError),
    /// The book has no two-sided market.
    #[error("ferrox book is one-sided or empty")]
    NoMid,
}

/// A reference price source.
pub trait ReferencePrice: Send + Sync {
    /// Reads the current price.
    fn price(&self) -> impl Future<Output = Result<RefPrice, PriceError>> + Send;
}

/// Decoded Pyth price message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PythPrice {
    /// Feed id.
    pub feed_id: [u8; 32],
    /// Price mantissa.
    pub price: i64,
    /// Confidence mantissa.
    pub conf: u64,
    /// Decimal exponent.
    pub expo: i32,
    /// Unix publish time.
    pub publish_time: i64,
}

/// Anchor discriminator of `PriceUpdateV2` (`sha256("account:PriceUpdateV2")[..8]`).
pub const PRICE_UPDATE_V2_DISCRIMINATOR: [u8; 8] = [0x22, 0xf1, 0x23, 0x63, 0x9d, 0x7e, 0xf4, 0xcd];

/// Decodes a `PriceUpdateV2` account:
/// discriminator, write authority (32), verification level (enum:
/// `Partial { num_signatures: u8 }` = 2 bytes, `Full` = 1 byte), then the
/// price message: feed id (32), price i64, conf u64, exponent i32,
/// publish time i64, previous publish time i64, EMA price i64, EMA conf u64;
/// then the posted slot u64.
pub fn decode_price_update(data: &[u8]) -> Result<PythPrice, PriceError> {
    let bad = PriceError::BadAccount;
    let rest = data
        .strip_prefix(&PRICE_UPDATE_V2_DISCRIMINATOR)
        .ok_or(bad("wrong discriminator"))?;
    let rest = rest.get(32..).ok_or(bad("truncated"))?;
    let rest = match rest.first() {
        Some(0) => rest.get(2..),
        Some(1) => rest.get(1..),
        _ => None,
    }
    .ok_or(bad("bad verification level"))?;
    let take = |off: usize, n: usize| rest.get(off..off + n).ok_or(bad("truncated"));
    let arr8 = |off: usize| -> Result<[u8; 8], PriceError> {
        take(off, 8)?.try_into().map_err(|_| bad("truncated"))
    };
    let feed_id: [u8; 32] = take(0, 32)?.try_into().map_err(|_| bad("truncated"))?;
    let expo_bytes: [u8; 4] = take(48, 4)?.try_into().map_err(|_| bad("truncated"))?;
    Ok(PythPrice {
        feed_id,
        price: i64::from_le_bytes(arr8(32)?),
        conf: u64::from_le_bytes(arr8(40)?),
        expo: i32::from_le_bytes(expo_bytes),
        publish_time: i64::from_le_bytes(arr8(52)?),
    })
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Validates a Pyth price and converts it to market units.
pub fn check_pyth(
    p: &PythPrice,
    units: &MarketUnits,
    now: i64,
    max_staleness_secs: u64,
    max_confidence_bps: u64,
) -> Result<RefPrice, PriceError> {
    let age = u64::try_from(now.saturating_sub(p.publish_time)).unwrap_or(0);
    if age > max_staleness_secs {
        return Err(PriceError::Stale {
            age,
            max: max_staleness_secs,
        });
    }
    let price = u64::try_from(p.price).map_err(|_| UnitError::NotPositive)?;
    if price == 0 {
        return Err(UnitError::NotPositive.into());
    }
    let conf_bps =
        u64::try_from(u128::from(p.conf) * 10_000 / u128::from(price)).unwrap_or(u64::MAX);
    if conf_bps > max_confidence_bps {
        return Err(PriceError::Uncertain {
            conf_bps,
            max: max_confidence_bps,
        });
    }
    Ok(RefPrice {
        mid: units.price_to_micro(p.price, p.expo)?,
        conf_bps,
        age_secs: age,
    })
}

/// Pyth price account read over RPC.
pub struct PythSource<R> {
    rpc: R,
    account: Pubkey,
    units: MarketUnits,
    max_staleness_secs: u64,
    max_confidence_bps: u64,
}

impl<R: ChainRpc> PythSource<R> {
    /// Source reading `account` through `rpc`.
    pub fn new(
        rpc: R,
        account: Pubkey,
        units: MarketUnits,
        max_staleness_secs: u64,
        max_confidence_bps: u64,
    ) -> Self {
        Self {
            rpc,
            account,
            units,
            max_staleness_secs,
            max_confidence_bps,
        }
    }
}

impl<R: ChainRpc> ReferencePrice for PythSource<R> {
    async fn price(&self) -> Result<RefPrice, PriceError> {
        let accounts = self.rpc.accounts(&[self.account]).await?;
        let data = accounts
            .data
            .into_iter()
            .next()
            .flatten()
            .ok_or(PriceError::BadAccount("not found"))?;
        let p = decode_price_update(&data)?;
        check_pyth(
            &p,
            &self.units,
            now_secs(),
            self.max_staleness_secs,
            self.max_confidence_bps,
        )
    }
}

/// A constant price.
pub struct FixedSource(pub MicroTicks);

impl ReferencePrice for FixedSource {
    async fn price(&self) -> Result<RefPrice, PriceError> {
        Ok(RefPrice {
            mid: self.0,
            conf_bps: 0,
            age_secs: 0,
        })
    }
}

/// The Ferrox book's mid price.
pub struct FerroxMidSource(pub FerroxApi);

impl ReferencePrice for FerroxMidSource {
    async fn price(&self) -> Result<RefPrice, PriceError> {
        let book = self.0.book(1).await?;
        let (Some(bid), Some(ask)) = (book.best_bid(), book.best_ask()) else {
            return Err(PriceError::NoMid);
        };
        let mid = (u128::from(bid) + u128::from(ask)) * MICRO / 2;
        let spread_bps =
            u64::try_from(u128::from(ask.saturating_sub(bid)) * 5_000 / u128::from(bid.max(1)))
                .unwrap_or(u64::MAX);
        Ok(RefPrice {
            mid: MicroTicks(mid),
            conf_bps: spread_bps,
            age_secs: 0,
        })
    }
}

/// Any configured source.
pub enum AnySource<R> {
    /// Pyth.
    Pyth(PythSource<R>),
    /// Constant.
    Fixed(FixedSource),
    /// Ferrox mid.
    FerroxMid(FerroxMidSource),
}

impl<R: ChainRpc> ReferencePrice for AnySource<R> {
    async fn price(&self) -> Result<RefPrice, PriceError> {
        match self {
            Self::Pyth(s) => s.price().await,
            Self::Fixed(s) => s.price().await,
            Self::FerroxMid(s) => s.price().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real devnet SOL/USD `PriceUpdateV2` account (fetched 2026-12-17).
    const DEVNET_SOL_USD: &str = "22f123639d7ef4cd60314704340deddf371fd42472148f248e9d1a6d1a5eb2ac3acd8b7fd5d6b24301ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d728857540100000057131d0000000000f8ffffff5bd2236b000000005ad2236b000000000693db5201000000151b1d0000000000400ed51f00000000";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const U: MarketUnits = MarketUnits {
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
        base_decimals: 9,
        quote_decimals: 6,
    };

    #[test]
    fn decodes_real_devnet_account() {
        let p = decode_price_update(&hex(DEVNET_SOL_USD)).unwrap();
        assert_eq!(p.feed_id[..4], [0xef, 0x0d, 0x8b, 0x6f]);
        assert_eq!(p.price, 5_709_990_002);
        assert_eq!(p.expo, -8);
        assert_eq!(p.conf, 1_905_495);
        let r = check_pyth(&p, &U, p.publish_time + 3, 60, 50).unwrap();
        // $57.09990002 → 57_099.90002 ticks.
        assert_eq!(r.mid, MicroTicks(57_099_900_020));
        assert_eq!((r.conf_bps, r.age_secs), (3, 3));
    }

    #[test]
    fn rejects_stale_uncertain_and_garbage() {
        let p = decode_price_update(&hex(DEVNET_SOL_USD)).unwrap();
        assert!(matches!(
            check_pyth(&p, &U, p.publish_time + 61, 60, 50),
            Err(PriceError::Stale { .. })
        ));
        assert!(matches!(
            check_pyth(&p, &U, p.publish_time, 60, 2),
            Err(PriceError::Uncertain { .. })
        ));
        let negative = PythPrice { price: -1, ..p };
        assert!(check_pyth(&negative, &U, p.publish_time, 60, 50).is_err());
        let mut data = hex(DEVNET_SOL_USD);
        data[0] ^= 1;
        assert!(decode_price_update(&data).is_err());
        assert!(decode_price_update(&hex(DEVNET_SOL_USD)[..60]).is_err());
    }
}
