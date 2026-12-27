#!/usr/bin/env bash
# Runs every check; there is no CI. Run
# `cargo fmt --all` first to fix formatting.
set -euo pipefail
cd "$(dirname "$0")/.."

install="cargo install --locked cargo-deny@0.22.2 typos-cli@1.53.0"
for tool in cargo-deny typos; do
  command -v "$tool" > /dev/null || { echo "Missing $tool. Install the tools with: $install"; exit 1; }
done

# Fail on warnings in this crate, not in dependencies.
export CARGO_BUILD_WARNINGS=deny

# The checks use --locked, so Cargo.lock must exist and be committed.
[ -f Cargo.lock ] || cargo generate-lockfile

cargo fmt --all --check
cargo clippy --all-targets --all-features --locked
cargo test --all-features --locked
url="${OPENSEARCH_URL:-http://localhost:9200}"
if curl -fsS "$url" > /dev/null 2>&1; then
  cargo test --all-features --locked --test end_to_end -- --ignored --test-threads 1
else
  echo "Skipped the end-to-end tests: no OpenSearch at $url; start it with: docker compose up -d --wait"
fi
cargo doc --no-deps --all-features --locked
cargo package --locked --allow-dirty --quiet
cargo deny check

# The web interface.
if command -v npm > /dev/null; then
  [ -d ui/node_modules ] || npm --prefix ui ci
  npm --prefix ui run check
else
  echo "Skipped the web interface checks: npm is not installed"
fi

typos

# The oldest supported Rust, if that toolchain is installed.
msrv=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
if rustup toolchain list | grep -q "^$msrv"; then
  cargo "+$msrv" check --locked --all-targets --all-features
else
  echo "Skipped the Rust $msrv check; install it with: rustup toolchain install $msrv --profile minimal"
fi
echo "All checks passed."
