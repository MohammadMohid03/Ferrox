//! Exact conversions between human prices, on-chain ticks/lots and atoms.
//!
//! Prices are never floats on any decision path. The reference price is
//! held as [`MicroTicks`] (ticks × 10^6) so spreads of a fraction of a tick
//! still round correctly; floats appear only in metrics output.

use ferrox_core::units::{BaseLots, PriceTicks};

/// Scale of [`MicroTicks`].
pub const MICRO: u128 = 1_000_000;

/// Conversion errors.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UnitError {
    /// The decimal string is malformed.
    #[error("invalid decimal {0:?}")]
    Malformed(String),
    /// More fraction digits than the token has decimals.
    #[error("{0:?} has more than {1} fraction digits")]
    TooPrecise(String, u32),
    /// The value does not fit.
    #[error("value out of range")]
    Overflow,
    /// A price that is zero or negative.
    #[error("price must be positive")]
    NotPositive,
}

/// Parses a non-negative decimal string (`"12.5"`) into atoms with
/// `decimals` fraction digits, exactly.
pub fn parse_decimal(s: &str, decimals: u32) -> Result<u128, UnitError> {
    let s = s.trim();
    let (int, frac, has_dot) = match s.split_once('.') {
        Some((i, f)) => (i, f, true),
        None => (s, "", false),
    };
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || (has_dot && !digits(frac)) {
        return Err(UnitError::Malformed(s.to_string()));
    }
    let frac_len = u32::try_from(frac.len()).map_err(|_| UnitError::Overflow)?;
    if frac_len > decimals {
        return Err(UnitError::TooPrecise(s.to_string(), decimals));
    }
    let scale = 10u128.checked_pow(decimals).ok_or(UnitError::Overflow)?;
    let int: u128 = int.parse().map_err(|_| UnitError::Overflow)?;
    let frac_val: u128 = if frac.is_empty() {
        0
    } else {
        frac.parse().map_err(|_| UnitError::Overflow)?
    };
    let frac_scaled = frac_val
        .checked_mul(
            10u128
                .checked_pow(decimals - frac_len)
                .ok_or(UnitError::Overflow)?,
        )
        .ok_or(UnitError::Overflow)?;
    int.checked_mul(scale)
        .and_then(|v| v.checked_add(frac_scaled))
        .ok_or(UnitError::Overflow)
}

/// Formats `atoms` with `decimals` fraction digits, trimming zeros.
pub fn format_decimal(atoms: i128, decimals: u32) -> String {
    let scale = 10i128.pow(decimals);
    let sign = if atoms < 0 { "-" } else { "" };
    let abs = atoms.unsigned_abs();
    let (int, frac) = (abs / scale.unsigned_abs(), abs % scale.unsigned_abs());
    if frac == 0 {
        return format!("{sign}{int}");
    }
    let frac = format!("{frac:0width$}", width = decimals as usize);
    format!("{sign}{int}.{}", frac.trim_end_matches('0'))
}

/// A price in millionths of a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MicroTicks(pub u128);

impl MicroTicks {
    /// From whole ticks.
    pub fn from_ticks(ticks: PriceTicks) -> Self {
        Self(u128::from(ticks.get()) * MICRO)
    }

    /// Rounded down to a valid tick (`None` below one tick or above u64).
    pub fn floor(self) -> Option<PriceTicks> {
        PriceTicks::new(u64::try_from(self.0 / MICRO).ok()?).ok()
    }

    /// Rounded up to a valid tick.
    pub fn ceil(self) -> Option<PriceTicks> {
        PriceTicks::new(u64::try_from(self.0.div_ceil(MICRO)).ok()?).ok()
    }

    /// Scales by `(10_000 + bps) / 10_000`; `bps` may be negative.
    pub fn shift_bps(self, bps: i64) -> Option<Self> {
        let factor = u128::try_from(10_000i64.checked_add(bps)?).ok()?;
        Some(Self(self.0.checked_mul(factor)? / 10_000))
    }

    /// Signed distance from `other` in basis points of `other`.
    pub fn bps_from(self, other: Self) -> i64 {
        if other.0 == 0 {
            return i64::MAX;
        }
        let diff = i128::try_from(self.0).unwrap_or(i128::MAX)
            - i128::try_from(other.0).unwrap_or(i128::MAX);
        i64::try_from(diff.saturating_mul(10_000) / i128::try_from(other.0).unwrap_or(i128::MAX))
            .unwrap_or(i64::MAX)
    }
}

/// A market's unit parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketUnits {
    /// Base atoms per lot.
    pub base_lot_size: u64,
    /// Quote atoms per lot per tick.
    pub quote_tick_size: u64,
    /// Base mint decimals.
    pub base_decimals: u8,
    /// Quote mint decimals.
    pub quote_decimals: u8,
}

impl MarketUnits {
    /// Quote atoms for `lots` at `price`: `ticks × lots × quote_tick_size`.
    pub fn notional(&self, price: PriceTicks, lots: BaseLots) -> u128 {
        u128::from(price.get()) * u128::from(lots.get()) * u128::from(self.quote_tick_size)
    }

    /// Quote atoms for `lots` at a fractional price.
    pub fn notional_micro(&self, price: MicroTicks, lots: i128) -> i128 {
        let per_lot =
            i128::try_from(price.0 * u128::from(self.quote_tick_size) / MICRO).unwrap_or(i128::MAX);
        per_lot.saturating_mul(lots)
    }

    /// Base atoms in `lots`.
    pub fn base_atoms(&self, lots: u64) -> u128 {
        u128::from(lots) * u128::from(self.base_lot_size)
    }

    /// Converts a human price `mantissa × 10^expo` (quote per base) to
    /// micro-ticks, rounding to nearest:
    /// `m × 10^expo × lot × 10^quote_dec × 10^6 / (tick × 10^base_dec)`.
    pub fn price_to_micro(&self, mantissa: i64, expo: i32) -> Result<MicroTicks, UnitError> {
        let m = u128::try_from(mantissa).map_err(|_| UnitError::NotPositive)?;
        self.micro_from(m, i64::from(expo))
    }

    fn micro_from(&self, m: u128, expo: i64) -> Result<MicroTicks, UnitError> {
        if m == 0 {
            return Err(UnitError::NotPositive);
        }
        let exp = i64::from(self.quote_decimals) + expo + 6 - i64::from(self.base_decimals);
        let pow = |e: i64| {
            u32::try_from(e)
                .ok()
                .and_then(|e| 10u128.checked_pow(e))
                .ok_or(UnitError::Overflow)
        };
        let mut num = m
            .checked_mul(u128::from(self.base_lot_size))
            .ok_or(UnitError::Overflow)?;
        let mut den = u128::from(self.quote_tick_size);
        if exp >= 0 {
            num = num.checked_mul(pow(exp)?).ok_or(UnitError::Overflow)?;
        } else {
            den = den.checked_mul(pow(-exp)?).ok_or(UnitError::Overflow)?;
        }
        Ok(MicroTicks((num + den / 2) / den))
    }

    /// Parses a human price (`"57.12"`) into micro-ticks, exactly up to
    /// the final rounding to a millionth of a tick.
    pub fn parse_price(&self, s: &str) -> Result<MicroTicks, UnitError> {
        let frac_digits = s.trim().split_once('.').map_or(0, |(_, f)| f.len());
        let frac_digits = u32::try_from(frac_digits).map_err(|_| UnitError::Overflow)?;
        let m = parse_decimal(s, frac_digits)?;
        self.micro_from(m, -i64::from(frac_digits))
    }

    /// Human price (for logs and messages).
    pub fn price_string(&self, price: MicroTicks) -> String {
        // quote per base = micro × tick × 10^base_dec / (lot × 10^quote_dec × 10^6)
        let num =
            price.0 * u128::from(self.quote_tick_size) * 10u128.pow(u32::from(self.base_decimals));
        let den =
            u128::from(self.base_lot_size) * 10u128.pow(u32::from(self.quote_decimals)) * MICRO;
        let scaled = num.saturating_mul(1_000_000_000) / den.max(1);
        format_decimal(i128::try_from(scaled).unwrap_or(i128::MAX), 9)
    }

    /// Approximate float of a price, for metrics only.
    pub fn price_f64(&self, price: MicroTicks) -> f64 {
        self.price_string(price).parse().unwrap_or(f64::NAN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// 1 lot = 0.001 base (9 dp); 1 tick = 1 quote atom (6 dp) per lot.
    const U: MarketUnits = MarketUnits {
        base_lot_size: 1_000_000,
        quote_tick_size: 1,
        base_decimals: 9,
        quote_decimals: 6,
    };

    #[test]
    fn parses_decimals_exactly() {
        assert_eq!(parse_decimal("12.5", 6), Ok(12_500_000));
        assert_eq!(parse_decimal("0.000001", 6), Ok(1));
        assert_eq!(parse_decimal("7", 0), Ok(7));
        assert!(matches!(
            parse_decimal("0.0000001", 6),
            Err(UnitError::TooPrecise(..))
        ));
        for bad in ["", ".5", "1.", "-1", "1e3", "abc", "1.2.3"] {
            assert!(
                matches!(parse_decimal(bad, 6), Err(UnitError::Malformed(_))),
                "{bad}"
            );
        }
        assert_eq!(format_decimal(12_500_000, 6), "12.5");
        assert_eq!(format_decimal(-1, 6), "-0.000001");
        assert_eq!(format_decimal(3_000_000, 6), "3");
    }

    #[test]
    fn pyth_price_to_ticks() {
        // $57.12 at expo -8 → 57.12 quote per base = 57_120 ticks.
        let p = U.price_to_micro(5_712_000_000, -8).unwrap();
        assert_eq!(p, MicroTicks(57_120 * MICRO));
        assert_eq!(U.parse_price("57.12").unwrap(), p);
        assert_eq!(U.price_string(p), "57.12");
        // Sub-tick precision survives: 57.1205 = 57_120.5 ticks.
        let p = U.parse_price("57.1205").unwrap();
        assert_eq!(p.floor().unwrap().get(), 57_120);
        assert_eq!(p.ceil().unwrap().get(), 57_121);
        assert!(U.price_to_micro(0, -8).is_err());
        assert!(U.price_to_micro(-5, -8).is_err());
    }

    #[test]
    fn notional_and_shift() {
        let price = PriceTicks::new(57_120).unwrap();
        // 10 lots = 0.01 base at 57.12 = 0.5712 quote = 571_200 atoms.
        assert_eq!(U.notional(price, BaseLots(10)), 571_200);
        let mid = MicroTicks::from_ticks(price);
        assert_eq!(mid.shift_bps(100).unwrap().0, 57_691_200_000);
        assert_eq!(mid.shift_bps(-100).unwrap().0, 56_548_800_000);
        assert_eq!(mid.shift_bps(-100).unwrap().bps_from(mid), -100);
    }

    proptest! {
        #[test]
        fn decimal_round_trip(atoms in 0u64..u64::MAX, decimals in 0u32..12) {
            let s = format_decimal(i128::from(atoms), decimals);
            prop_assert_eq!(parse_decimal(&s, decimals), Ok(u128::from(atoms)));
        }

        #[test]
        fn floor_ceil_bracket(micro in MICRO..(u128::from(u64::MAX) * MICRO)) {
            let p = MicroTicks(micro);
            let (f, c) = (p.floor().unwrap(), p.ceil().unwrap());
            prop_assert!(MicroTicks::from_ticks(f) <= p && p <= MicroTicks::from_ticks(c));
            prop_assert!(c.get() - f.get() <= 1);
        }
    }
}
