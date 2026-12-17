#!/usr/bin/env bash
# Builds the program and prints the compute-unit table (markdown).
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
"$REPO_ROOT/scripts/build-program.sh" >/dev/null 2>&1
cargo test -q -p ferrox-tests --test compute_units -- --nocapture 2>&1 | grep -E '^\|'
