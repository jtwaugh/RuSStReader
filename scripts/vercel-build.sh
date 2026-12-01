#!/usr/bin/env bash
# Builds the WASM frontend into web/pkg for Vercel deployments.
# Vercel's build image has no Rust toolchain, so install one plus wasm-pack first.
set -euo pipefail

WASM_PACK_VERSION="0.15.1"
WASM_PACK_SHA256="410101009739b9d01c7d5affaaad6e9c9a24b4cba6791a4805db8e89b9bf7af2"

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export PATH="$CARGO_HOME/bin:$PATH"

if ! command -v rustup >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
fi
rustup target add wasm32-unknown-unknown

if ! command -v wasm-pack >/dev/null 2>&1; then
  archive="wasm-pack-v${WASM_PACK_VERSION}-x86_64-unknown-linux-musl"
  tmp="$(mktemp -d)"
  curl --proto '=https' --tlsv1.2 -sSfL -o "$tmp/wasm-pack.tar.gz" \
    "https://github.com/wasm-bindgen/wasm-pack/releases/download/v${WASM_PACK_VERSION}/${archive}.tar.gz"
  echo "${WASM_PACK_SHA256}  $tmp/wasm-pack.tar.gz" | sha256sum -c -
  tar -xzf "$tmp/wasm-pack.tar.gz" -C "$tmp"
  install -m 0755 "$tmp/${archive}/wasm-pack" "$CARGO_HOME/bin/wasm-pack"
  rm -rf "$tmp"
fi

wasm-pack build crates/rss-reader-wasm --target web --out-dir ../../web/pkg --release

# wasm-pack drops a catch-all .gitignore into pkg/; remove it so it can't filter the output.
rm -f web/pkg/.gitignore
