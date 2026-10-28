#!/usr/bin/env bash
# The one gate: humans, hooks and agents all run this.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
if ! command -v cargo-deny >/dev/null; then
  echo "cargo-deny is missing: cargo install --locked cargo-deny" >&2
  exit 1
fi
cargo deny check
