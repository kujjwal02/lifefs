# Recipes for every check and dev loop. `just --list` shows them.

set shell := ["bash", "-euo", "pipefail", "-c"]

import? 'just/docs.just'
import 'just/dev.just'

default:
    @just --list

# Every static check. The gate for a change until the hardening phase.
check: check-rust check-ts check-files check-arch

check-rust:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked --quiet -- -D warnings
    cargo deny --log-level error check
    bun scripts/check-unused-deps.ts
    bun scripts/check-log-fields.ts

# Package typecheck runs first: it generates the types that ESLint reads.
check-ts:
    bun x --bun biome format .
    bun run --filter '*' typecheck
    bun x --bun tsc -p tsconfig.json
    bun x --bun eslint . --max-warnings 0

check-files:
    RUST_LOG=warn taplo fmt --check
    typos
    rumdl check .
    bun scripts/check-file-size.ts

# Fix what the formatters can fix.
fmt:
    cargo fmt --all
    bun x --bun biome format --write .
    RUST_LOG=warn taplo fmt
    rumdl fmt .

# Install git hooks: fast checks before commit, clippy before push.
hooks:
    lefthook install
