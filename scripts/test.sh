#!/usr/bin/env bash
# Runs the whole test suite: engine unit/property tests, LiteSVM tests
# against the freshly built program, and the indexer/API database tests.
#
# Database tests need a Postgres where the user may create databases
# (`#[sqlx::test]` makes one per test). Default: the dev container from
#   docker run -d --name ferrox-pg -p 5432:5432 \
#     -e POSTGRES_USER=ferrox -e POSTGRES_PASSWORD=ferrox postgres:17-alpine
# The end-to-end test is separate: scripts/e2e.sh.
#
# Usage: scripts/test.sh [extra cargo test args]
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
export DATABASE_URL="${DATABASE_URL:-postgres://ferrox:ferrox@127.0.0.1:5432/ferrox}"
"$REPO_ROOT/scripts/build-program.sh" >/dev/null
cargo test --workspace "$@"
