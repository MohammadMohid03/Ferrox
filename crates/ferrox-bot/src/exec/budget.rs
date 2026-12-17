//! Compute-budget instructions and priority-fee selection.

use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::pubkey::Pubkey;

/// The compute-budget program.
pub const COMPUTE_BUDGET_PROGRAM: Pubkey =
    Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
/// Largest compute-unit limit a transaction may request.
pub const MAX_COMPUTE_UNITS: u32 = 1_400_000;

/// `SetComputeUnitLimit` (instruction tag 2, then the limit as u32 LE).
pub fn set_compute_unit_limit(units: u32) -> Instruction {
    let mut data = vec![2];
    data.extend_from_slice(&units.to_le_bytes());
    Instruction {
        program_id: COMPUTE_BUDGET_PROGRAM,
        accounts: vec![],
        data,
    }
}

/// `SetComputeUnitPrice` (tag 3, then micro-lamports per CU as u64 LE).
pub fn set_compute_unit_price(micro_lamports: u64) -> Instruction {
    let mut data = vec![3];
    data.extend_from_slice(&micro_lamports.to_le_bytes());
    Instruction {
        program_id: COMPUTE_BUDGET_PROGRAM,
        accounts: vec![],
        data,
    }
}

/// The `percentile` (0–100) of recent fees, clamped to `[min, max]`.
/// With no samples, `min`.
pub fn pick_priority_fee(mut samples: Vec<u64>, percentile: u8, min: u64, max: u64) -> u64 {
    if samples.is_empty() {
        return min;
    }
    samples.sort_unstable();
    let n = samples.len();
    // Nearest-rank: the smallest sample with at least p% of samples ≤ it.
    let rank = (usize::from(percentile.min(100)) * n)
        .div_ceil(100)
        .clamp(1, n);
    samples[rank - 1].clamp(min, max)
}

/// Compute-unit limit for a simulated usage plus `margin_pct` headroom.
pub fn compute_limit(simulated: u64, margin_pct: u32) -> u32 {
    let with_margin = simulated.saturating_mul(100 + u64::from(margin_pct)) / 100 + 1_000;
    u32::try_from(with_margin)
        .unwrap_or(MAX_COMPUTE_UNITS)
        .min(MAX_COMPUTE_UNITS)
}

/// Accounts written by `ixs` (deduplicated, at most 128 as RPC allows).
pub fn writable_accounts(ixs: &[Instruction]) -> Vec<Pubkey> {
    let mut out: Vec<Pubkey> = Vec::new();
    for meta in ixs.iter().flat_map(|ix| &ix.accounts) {
        if meta.is_writable && !out.contains(&meta.pubkey) && out.len() < 128 {
            out.push(meta.pubkey);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn encodes_compute_budget_instructions() {
        assert_eq!(
            set_compute_unit_limit(200_000).data,
            [2, 0x40, 0x0d, 0x03, 0x00]
        );
        assert_eq!(set_compute_unit_price(5).data, [3, 5, 0, 0, 0, 0, 0, 0, 0]);
        assert!(set_compute_unit_limit(1).accounts.is_empty());
    }

    #[test]
    fn percentile_fee() {
        let s = vec![0, 0, 10, 20, 30, 40, 50, 60, 70, 1_000];
        assert_eq!(pick_priority_fee(s.clone(), 50, 0, u64::MAX), 30);
        assert_eq!(pick_priority_fee(s.clone(), 75, 0, u64::MAX), 60);
        assert_eq!(pick_priority_fee(s.clone(), 100, 0, 500), 500); // capped
        assert_eq!(pick_priority_fee(s, 0, 7, 500), 7); // floored
        assert_eq!(pick_priority_fee(vec![], 75, 3, 500), 3);
        assert_eq!(compute_limit(50_000, 20), 61_000);
        assert_eq!(compute_limit(u64::MAX, 20), MAX_COMPUTE_UNITS);
    }

    proptest! {
        #[test]
        fn fee_is_a_clamped_sample(s in proptest::collection::vec(0u64..1_000_000, 1..200), p in 0u8..=100, min in 0u64..1000, span in 0u64..1_000_000) {
            let max = min + span;
            let fee = pick_priority_fee(s.clone(), p, min, max);
            prop_assert!(fee >= min && fee <= max);
            prop_assert!(s.iter().any(|&x| x.clamp(min, max) == fee));
        }
    }
}
