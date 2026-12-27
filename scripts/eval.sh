#!/usr/bin/env bash
# Measures search quality on three crates this project depends on. Cargo.lock
# pins their versions, so the result is the same on every machine.
#
# The first run takes minutes, because the model reads every function. After a
# change to src/index.json or src/chunk.rs: RECREATE=1 scripts/eval.sh
set -euo pipefail
cd "$(dirname "$0")/.."

export CODESCOUT_INDEX=codescout-eval
sources=()
while IFS= read -r directory; do
  sources+=("$directory")
done < <(
  cargo metadata --format-version 1 --locked |
    grep -oE '"manifest_path":"[^"]*/(tokio|clap_builder|ignore)-[0-9][^/"]*/Cargo\.toml"' |
    sed -E 's/"manifest_path":"(.*)\/Cargo\.toml"/\1/' | sort -u
)
[ "${#sources[@]}" -eq 3 ] || { echo "Expected 3 crates, found ${#sources[@]}"; exit 1; }

cargo run --quiet --release --locked -- index ${RECREATE:+--recreate} "${sources[@]}"
cargo run --quiet --release --locked -- eval eval/questions.json "$@"
