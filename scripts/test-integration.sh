#!/usr/bin/env bash
# Runs only the LiteSVM integration tests (program must already be built).
# Usage: scripts/test-integration.sh [cargo test args]
# Set FERROX_TEST_LOG to also write the full output to a file.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
if [ -n "${FERROX_TEST_LOG:-}" ]; then
  cargo test -p ferrox-tests "$@" >"$FERROX_TEST_LOG" 2>&1
else
  cargo test -p ferrox-tests "$@"
fi
