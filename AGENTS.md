# AGENTS.md

Rust bin crate. This file is the only process document: keep changes small and do not add plan, handover or design-note files. Put decisions in the pull request description.

## Commands

```sh
cargo fmt --all
scripts/check.sh   # all checks; it says what to install if a tool is missing
```

Run both in one shell command (`cargo fmt --all && scripts/check.sh`) before you say a change is done. There is no CI: this script is the only gate. Keep to the `rust-version` in `Cargo.toml`: the script checks it when that toolchain is installed.

`ui/` is a vibe.js app (npm). `ui/src/components/ui/` and `ui/src/vibecn.css` are copied in by the vibecn CLI: put changes elsewhere, such as the green theme in `ui/src/style.css`. `ui/src/api.ts` describes what `src/serve.rs` answers; change both together.

## Rules

- The lints in `Cargo.toml` enforce the code rules: no `unsafe`, no `unwrap`/`expect`/`panic!` outside tests, docs with `# Errors` and `# Panics` sections on public items. Fix the code. An `#[allow]` needs `reason = "..."`; a lint enforces that.
- Doc examples use `?`, not `unwrap`.
- A new dependency: add it with `cargo add`, which picks a version that fits `rust-version`. Check its licence against `deny.toml` and prefer `default-features = false`.
- Commit `Cargo.lock`; the checks build with `--locked`.
- Never commit secrets, `.env` files, tokens, personal paths or personal email addresses.
- Commit messages follow Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`).
