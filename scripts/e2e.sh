#!/usr/bin/env bash
# End-to-end tests: builds the program, starts the docker-compose stack,
# places orders through the SDK and checks the API, then runs the market
# maker against the program. Localnet only.
#
#   scripts/e2e.sh            # run and tear down
#   KEEP=1 scripts/e2e.sh     # leave the stack running afterwards
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/wsl-env.sh 2>/dev/null || true

[ -f target/deploy/ferrox_clob.so ] || scripts/build-program.sh
docker compose up --build --wait
trap '[ "${KEEP:-0}" = 1 ] || docker compose down -v' EXIT

cargo test -p ferrox-e2e -- --ignored --nocapture
