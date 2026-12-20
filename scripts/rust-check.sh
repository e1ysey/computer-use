#!/usr/bin/env bash
# Build the Rust implementation, run its test suite, then verify wire and
# behaviour parity against the Node reference (mock backend, isolated dirs).
#
#   scripts/rust-check.sh
#
# Requires: cargo, node (for the reference daemon/CLI/MCP), python3.
# Nothing here touches the user's running daemon or real desktop input.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root/rust"

echo "── cargo build --release"
cargo build --release

echo "── cargo test --workspace"
cargo test --workspace

export COMPUTER_USE_RUST_DIR="$root/rust/target/release"
cd "$root"

for t in smoke_rust_daemon parity_rust_vs_js parity_http parity_mcp parity_cli parity_flow; do
  echo "── $t"
  python3 "rust/tests/parity/$t.py"
done

echo
echo "All Rust checks passed."
echo "Optional, needs an X display + Linux helper: python3 rust/tests/parity/smoke_rust_vendor.py"
echo "Benchmark vs Node:                          python3 rust/tests/parity/bench_rust_vs_js.py"
