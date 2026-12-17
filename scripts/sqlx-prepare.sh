#!/usr/bin/env bash
# Applies migrations to $DATABASE_URL and refreshes the committed .sqlx
# query cache. Run after changing any sqlx::query! macro or migration.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
export DATABASE_URL="${DATABASE_URL:-postgres://ferrox:ferrox@127.0.0.1:5432/ferrox}"
sqlx migrate run --source migrations
cargo sqlx prepare --workspace -- --all-targets
