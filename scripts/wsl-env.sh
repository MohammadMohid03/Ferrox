#!/usr/bin/env bash
# Shared environment for building Ferrox inside WSL/Linux.
# Builds use a target dir on the Linux filesystem: compiling through /mnt/c
# is several times slower.
export PATH="$HOME/.local/share/solana/install/active_release/bin:$HOME/.avm/bin:$HOME/.cargo/bin:$PATH"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export REPO_ROOT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/ferrox-target}"
export FERROX_PROGRAM_SO="$REPO_ROOT/target/deploy/ferrox_clob.so"
