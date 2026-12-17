#!/usr/bin/env bash
# Generates the Anchor IDL (JSON + TypeScript) into idl/.
# Uses `anchor idl build`, which only compiles the program's IDL tests, so it
# never needs (or generates) a program keypair.
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
mkdir -p idl
anchor idl build -p ferrox_clob -o idl/ferrox_clob.json -t idl/ferrox_clob.ts
echo "wrote idl/ferrox_clob.json and idl/ferrox_clob.ts"
