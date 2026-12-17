#!/usr/bin/env bash
# Formatting and lint gate (same as CI): fmt check + clippy with -D warnings.
# SQLX_OFFLINE makes the sqlx macros use the committed .sqlx cache, so a
# query changed without `cargo sqlx prepare --workspace` fails here.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
cargo fmt --all -- --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets -- -D warnings
