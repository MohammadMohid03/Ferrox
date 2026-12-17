//! Candle resolutions and bucketing.

use chrono::{DateTime, Utc};

/// A candle resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// One minute.
    M1,
    /// Five minutes.
    M5,
    /// One hour.
    H1,
}

impl Resolution {
    /// Every resolution the indexer maintains.
    pub const ALL: [Self; 3] = [Self::M1, Self::M5, Self::H1];

    /// Database / API label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::M1 => "1m",
            Self::M5 => "5m",
            Self::H1 => "1h",
        }
    }

    /// Length in seconds.
    pub const fn seconds(self) -> i64 {
        match self {
            Self::M1 => 60,
            Self::M5 => 300,
            Self::H1 => 3600,
        }
    }

    /// Start of the bucket containing `ts` (buckets are aligned to the Unix
    /// epoch, so they line up across resolutions).
    pub fn bucket(self, ts: DateTime<Utc>) -> DateTime<Utc> {
        let secs = ts.timestamp().div_euclid(self.seconds()) * self.seconds();
        // Flooring a valid timestamp always yields a valid timestamp.
        DateTime::from_timestamp(secs, 0).unwrap_or(ts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    #[test]
    fn buckets_floor_to_resolution() {
        let t = at(1_800_000_000 + 3 * 3600 + 7 * 60 + 42); // hh:07:42 in some hour
        assert_eq!(
            Resolution::M1.bucket(t),
            at(1_800_000_000 + 3 * 3600 + 7 * 60)
        );
        assert_eq!(
            Resolution::M5.bucket(t),
            at(1_800_000_000 + 3 * 3600 + 5 * 60)
        );
        assert_eq!(Resolution::H1.bucket(t), at(1_800_000_000 + 3 * 3600));
        // Exactly on a boundary stays put.
        assert_eq!(Resolution::H1.bucket(at(1_800_000_000)), at(1_800_000_000));
    }

    proptest::proptest! {
        #[test]
        fn bucket_contains_timestamp(secs in 0i64..4_000_000_000) {
            for r in Resolution::ALL {
                let b = r.bucket(at(secs));
                proptest::prop_assert!(b <= at(secs));
                proptest::prop_assert!(at(secs).timestamp() - b.timestamp() < r.seconds());
                proptest::prop_assert_eq!(b.timestamp() % r.seconds(), 0);
            }
        }
    }
}
