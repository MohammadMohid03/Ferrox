#!/usr/bin/env bash
# Builds the on-chain program to target/deploy/ferrox_clob.so.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
cargo build-sbf --manifest-path programs/ferrox_clob/Cargo.toml --sbf-out-dir "$REPO_ROOT/target/deploy" "$@"
ls -l "$FERROX_PROGRAM_SO"
