#!/usr/bin/env bash
# Trident fuzzing of the on-chain program (place_order, cancel_order,
# consume_events, withdraw) with invariant checks. Localnet-free: runs in
# TridentSVM, in-process.
#
#   scripts/fuzz.sh                                  # default budget
#   FERROX_FUZZ_ITERATIONS=5000 scripts/fuzz.sh      # longer run
#   TRIDENT_FUZZ_SEED=<hex> scripts/fuzz.sh          # reproducible run
#   TRIDENT_FUZZ_DEBUG=<hex> scripts/fuzz.sh         # replay one failing iteration
#
# TridentSVM embeds an Agave 2.x runtime, which cannot load SBPF v3 (the
# toolchain default), so this builds the same source for SBPF v0.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
cargo build-sbf --manifest-path programs/ferrox_clob/Cargo.toml --arch v0 \
  --sbf-out-dir "$REPO_ROOT/target/fuzz-sbf"

cd trident-tests
export TRIDENT_EXIT_CODE_MODE=all
# Its own target dir: the fuzz workspace has a separate Cargo.lock.
export CARGO_TARGET_DIR="${FERROX_FUZZ_TARGET_DIR:-$HOME/.cache/ferrox-fuzz-target}"
cargo run --release --bin fuzz_0
