//! Conversion from on-chain units to human-readable decimal strings.
//!
//! Everything stays exact integer/decimal arithmetic: no floats. Integers
//! are returned as strings too, because JSON numbers lose precision above
//! 2^53 in JavaScript.

use bigdecimal::num_bigint::BigInt;
use bigdecimal::{BigDecimal, RoundingMode};

/// Fraction digits used when a price is not a terminating decimal.
pub const PRICE_SCALE: i64 = 12;

/// A market's unit parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Units {
    /// Base atoms per lot.
    pub base_lot_size: BigDecimal,
    /// Quote atoms per lot per tick.
    pub quote_tick_size: BigDecimal,
    /// Base mint decimals.
    pub base_decimals: u32,
    /// Quote mint decimals.
    pub quote_decimals: u32,
}

fn pow10(exp: u32) -> BigDecimal {
    BigDecimal::new(BigInt::from(10u8).pow(exp), 0)
}

/// Integer string without a fractional part (NUMERIC columns read back as
/// `BigDecimal` with scale 0).
pub fn int(v: &BigDecimal) -> String {
    v.with_scale(0).to_string()
}

impl Units {
    /// Quote tokens per base token for `ticks`:
    /// `ticks × tick × 10^base_dec / (lot × 10^quote_dec)`.
    ///
    /// Exact when the result terminates within [`PRICE_SCALE`] digits,
    /// otherwise rounded half-to-even. Trailing zeros are removed.
    pub fn price(&self, ticks: &BigDecimal) -> String {
        let num = ticks * &self.quote_tick_size * pow10(self.base_decimals);
        let den = &self.base_lot_size * pow10(self.quote_decimals);
        // `den` is never zero: lot sizes are validated non-zero on-chain.
        let value = num / den;
        value
            .with_scale_round(PRICE_SCALE, RoundingMode::HalfEven)
            .normalized()
            .to_plain_string()
    }

    /// Base tokens in `lots` (always exact).
    pub fn size(&self, lots: &BigDecimal) -> String {
        (lots * &self.base_lot_size / pow10(self.base_decimals))
            .normalized()
            .to_plain_string()
    }

    /// Quote tokens in `atoms` (always exact).
    pub fn quote(&self, atoms: &BigDecimal) -> String {
        (atoms / pow10(self.quote_decimals))
            .normalized()
            .to_plain_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(v: u64) -> BigDecimal {
        BigDecimal::from(v)
    }

    fn units() -> Units {
        // 1 lot = 0.001 base (9 dp), 1 tick = 0.000001 quote per lot (6 dp).
        Units {
            base_lot_size: d(1_000_000),
            quote_tick_size: d(1),
            base_decimals: 9,
            quote_decimals: 6,
        }
    }

    #[test]
    fn prices_and_sizes() {
        let u = units();
        // 1500 ticks = 0.0015 quote per lot of 0.001 base = 1.5 quote per base.
        assert_eq!(u.price(&d(1_500)), "1.5");
        assert_eq!(u.price(&d(1_000)), "1");
        assert_eq!(u.size(&d(2_500)), "2.5");
        assert_eq!(u.quote(&d(1_234_567)), "1.234567");
        assert_eq!(int(&d(42)), "42");
    }

    #[test]
    fn non_terminating_price_is_rounded() {
        let u = Units {
            base_lot_size: d(3),
            quote_tick_size: d(1),
            base_decimals: 0,
            quote_decimals: 0,
        };
        assert_eq!(u.price(&d(1)), "0.333333333333");
        assert_eq!(u.price(&d(2)), "0.666666666667");
    }

    #[test]
    fn huge_values_stay_exact() {
        let u = Units {
            base_lot_size: d(1),
            quote_tick_size: d(u64::MAX),
            base_decimals: 0,
            quote_decimals: 0,
        };
        let p = u.price(&d(u64::MAX));
        assert_eq!(p, "340282366920938463426481119284349108225");
    }
}
