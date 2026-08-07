#!/usr/bin/env bash
# Rebuild the Rust core → wasm and refresh the served copy.
set -e
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:/opt/homebrew/bin:$PATH"
cd "$(dirname "$0")/gb-core"
cargo build --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/gb_core.wasm ../public/gb_core.wasm
echo "updated public/gb_core.wasm"
