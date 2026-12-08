#!/usr/bin/env bash
set -euo pipefail
: "${RUNNER_TEMP:?}" "${GITHUB_PATH:?}"
toolchain="$RUNNER_TEMP/chainproof-solana"
mkdir -p "$toolchain/bin"
curl --fail --location --silent --show-error --retry 3 \
  https://github.com/anza-xyz/agave/releases/download/v2.3.13/solana-release-x86_64-unknown-linux-gnu.tar.bz2 \
  -o "$toolchain/agave.tar.bz2"
tar -xjf "$toolchain/agave.tar.bz2" -C "$toolchain"
curl --fail --location --silent --show-error --retry 3 \
  https://github.com/solana-foundation/anchor/releases/download/v0.32.1/anchor-0.32.1-x86_64-unknown-linux-gnu \
  -o "$toolchain/bin/anchor"
chmod +x "$toolchain/bin/anchor"
"$toolchain/bin/anchor" --version
"$toolchain/solana-release/bin/solana" --version
printf '%s\n' "$toolchain/bin" "$toolchain/solana-release/bin" >> "$GITHUB_PATH"
