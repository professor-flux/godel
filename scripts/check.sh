#!/usr/bin/env bash
# The one gate: humans, hooks, agents and CI all run this.
set -euo pipefail
cd "$(dirname "$0")/.."

# The purity tests read every platform's dependencies offline.
cargo fetch --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
if ! command -v cargo-deny >/dev/null; then
  echo "cargo-deny is missing: cargo install --locked cargo-deny" >&2
  exit 1
fi
cargo deny check
if ! command -v shellcheck >/dev/null; then
  echo "shellcheck is missing: brew install shellcheck, or your package manager's" >&2
  exit 1
fi
shellcheck install.sh scripts/check.sh scripts/stamp-install.sh scripts/release-notes.sh .githooks/*
