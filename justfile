# Recipes for every check and dev loop. `just --list` shows them.

set shell := ["bash", "-euo", "pipefail", "-c"]

import? 'just/docs.just'
import 'just/dev.just'
import 'just/e2e.just'
import 'just/mc.just'
import 'just/db.just'
import 'just/vm.just'

default:
    @just --list

# Every static check. The gate for a change until the hardening phase.
check: check-rust check-oracle check-openapi check-extension-types check-ts check-files check-arch

# The oracle workspace holds unrefactored mc code, so only its own package is linted.
check-oracle:
    cargo clippy --manifest-path tools/oracle/Cargo.toml -p lifefs-oracle --no-deps --locked --quiet -- -D warnings

check-rust:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked --quiet -- -D warnings
    cargo deny --log-level error check
    bun scripts/check-unused-deps.ts
    bun scripts/check-log-fields.ts

# Write openapi.json from the server's routes and regenerate the TypeScript client from it.
openapi:
    cargo run --quiet --locked -p lifefs-server -- write-openapi openapi.json
    bun x --bun biome format --write openapi.json
    bun run --filter '@lifefs/api-client' generate

# Fails when openapi.json or the generated client differs from what the server's routes produce.
check-openapi: openapi
    git diff --exit-code -- openapi.json packages/api-client/src/gen

# Write the extension's wire types from the Rust host messages and Meet call events.
extension-types:
    rm -rf apps/extension/src/gen
    cargo run --quiet --locked -p lifefs-native-host --example export_types -- apps/extension/src/gen
    cargo run --quiet --locked -p lifefs-source-meet --example export_types -- apps/extension/src/gen

# Fails when apps/extension/src/gen differs from what the Rust types produce.
check-extension-types: extension-types
    git diff --exit-code -- apps/extension/src/gen
    test -z "$(git ls-files --others --exclude-standard apps/extension/src/gen)"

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

# Live runs: build the server, the CLI and the kit once, then run the kit from the repo root.
# `just live batch <steps file>`, `just live run <scenario>`, `just live --help`.
[positional-arguments]
live *args:
    cargo build --quiet --locked -p lifefs-server -p lifefs-cli -p lifefs-live
    "${CARGO_TARGET_DIR:-target}/debug/lifefs-live" "$@"
