#!/usr/bin/env bash
# One-time developer setup for Linux/WSL (after the apt packages in README).
set -euo pipefail
source "$(dirname "$0")/wsl-env.sh"
cd "$REPO_ROOT"
rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" \
  --profile minimal -c rustfmt -c clippy
if ! command -v anchor >/dev/null || [ "$(anchor --version)" != "anchor-cli 1.2.2" ]; then
  cargo install anchor-cli --version 1.2.2 --locked
fi
anchor --version
solana --version
