#!/usr/bin/env bash
# Local checks that mirror CI (spec 07 §3). Windows code is type-checked, not linked.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings

if [ -f crates/pettan-core/examples/dump_params.rs ] && [ -d streamdeck ]; then
  cargo run -q -p pettan-core --example dump_params > streamdeck/src/params.generated.json
  git diff --exit-code streamdeck/src/params.generated.json
fi

if [ -f streamdeck/package.json ]; then
  (cd streamdeck && npm ci && npm run lint && npm run typecheck && npm test && npm run build && npm run validate)
fi
./.github/scripts/test-resolve-release.sh
echo "all checks passed"
