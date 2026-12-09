# Recipes for every check and dev loop. `just --list` shows them.

set shell := ["bash", "-euo", "pipefail", "-c"]

import? 'just/docs.just'
import 'just/dev.just'
import 'just/e2e.just'
import 'just/mc.just'
import 'just/inject.just'
import 'just/db.just'
import 'just/vm.just'
import 'just/worktree.just'
import 'just/release.just'

default:
    @just --list

gen_dir := ".scratch/check-gen"

# Every static check, groups in parallel. The gate for a change until the hardening phase.
check:
    #!/usr/bin/env bash
    # Each group runs its own steps in order. Nothing here writes a tracked file: generators write
    # to {{ gen_dir }}, and the diffs run last, against the files as the git index holds them.
    set -uo pipefail
    status=0
    scripts/run-parallel.sh check-rust check-oracle gen-openapi gen-extension-types gen-bindings check-files check-web || status=1
    scripts/run-parallel.sh diff-openapi diff-extension-types diff-bindings || status=1
    exit "$status"

# The oracle workspace holds unrefactored mc code, so only its own package is linted.
check-oracle:
    cargo clippy --manifest-path tools/oracle/Cargo.toml -p lifefs-oracle --no-deps --locked --quiet -- -D warnings

check-rust:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked --quiet -- -D warnings
    cargo deny --log-level error check
    bun scripts/check-unused-deps.ts
    bun scripts/check-log-fields.ts
    bun scripts/check-sqlx-cache.ts

# Write openapi.json from the server's routes and regenerate the TypeScript client from it.
openapi:
    cargo run --quiet --locked -p lifefs-server -- write-openapi openapi.json
    bun x --bun biome format --write openapi.json
    bun run --filter '@lifefs/api-client' generate

# Generate openapi.json and the TypeScript client into {{ gen_dir }}, leaving tracked files alone.
gen-openapi:
    #!/usr/bin/env bash
    set -euo pipefail
    out="{{ gen_dir }}/openapi"
    rm -rf "$out" && mkdir -p "$out"
    cargo run --quiet --locked -p lifefs-server -- write-openapi "$out/raw.json"
    bun x --bun biome format --stdin-file-path=openapi.json <"$out/raw.json" >"$out/openapi.json"
    rm "$out/raw.json"
    cd packages/api-client && bun x --bun openapi-typescript "../../$out/openapi.json" -o "../../$out/schema.d.ts"

# Fails when the committed openapi.json or generated client differs from what the server's routes produce.
diff-openapi:
    scripts/diff-index.sh openapi.json {{ gen_dir }}/openapi/openapi.json
    scripts/diff-index.sh packages/api-client/src/gen/schema.d.ts {{ gen_dir }}/openapi/schema.d.ts

check-openapi: gen-openapi diff-openapi

# Write the extension's wire types from the Rust host messages and Meet call events.
extension-types:
    rm -rf apps/extension/src/gen
    cargo run --quiet --locked -p lifefs-native-host --example export_types -- apps/extension/src/gen
    cargo run --quiet --locked -p lifefs-source-meet --example export_types -- apps/extension/src/gen

# Generate the extension's wire types into {{ gen_dir }}, leaving tracked files alone.
gen-extension-types:
    #!/usr/bin/env bash
    set -euo pipefail
    out="{{ gen_dir }}/extension"
    rm -rf "$out" && mkdir -p "$out"
    cargo run --quiet --locked -p lifefs-native-host --example export_types -- "$out"
    cargo run --quiet --locked -p lifefs-source-meet --example export_types -- "$out"

# Fails when the committed apps/extension/src/gen differs from what the Rust types produce, extra or missing files included.
diff-extension-types:
    scripts/diff-index.sh apps/extension/src/gen {{ gen_dir }}/extension

check-extension-types: gen-extension-types diff-extension-types

# Write the desktop's command bindings from the Tauri commands.
bindings:
    cargo run --quiet --locked -p lifefs-desktop -- write-bindings apps/desktop/src/gen/bindings.ts

# Generate the desktop's command bindings into {{ gen_dir }}, leaving tracked files alone.
gen-bindings:
    #!/usr/bin/env bash
    set -euo pipefail
    out="{{ gen_dir }}/bindings"
    rm -rf "$out" && mkdir -p "$out"
    cargo run --quiet --locked -p lifefs-desktop -- write-bindings "$out/bindings.ts"

# Fails when the committed apps/desktop/src/gen/bindings.ts differs from what the Tauri commands produce.
diff-bindings:
    scripts/diff-index.sh apps/desktop/src/gen/bindings.ts {{ gen_dir }}/bindings/bindings.ts

check-bindings: gen-bindings diff-bindings

# Formatting, then types, then the rest at once. The committed client is what tsc, ESLint and knip read.
check-web:
    bun x --bun biome format .
    bun run --filter '*' typecheck
    scripts/run-parallel.sh check-tsc-root check-eslint check-arch check-dead-code

# Unused files, exports and dependencies in the TypeScript workspaces (knip.jsonc).
check-dead-code:
    bun x --bun knip --no-progress

check-tsc-root:
    bun x --bun tsc -p tsconfig.json

check-eslint:
    bun x --bun eslint . --max-warnings 0

# The same steps as check-web, in order, for a failure that needs one step's output alone.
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

# Live runs: build the server, the CLI and the kit in one command, then run the built kit from the
# repo root. A second `cargo run -p lifefs-live` would resolve features for the kit alone and could
# relink it on every run. The kit's path is the one cargo reports for the build, so the target dir
# and `CARGO_BUILD_TARGET` come from cargo itself. Needs `jq` (`brew install jq` on the Mac).
# `just live batch "<step>"...`, `just live run <scenario>`, `just live --help`.
[positional-arguments]
live *args:
    #!/usr/bin/env bash
    set -euo pipefail
    command -v jq >/dev/null || { echo "just live: needs jq to read cargo's build report (brew install jq)" >&2; exit 1; }
    kit=$(cargo build --quiet --locked --message-format=json-render-diagnostics \
        -p lifefs-server -p lifefs-cli -p lifefs-live \
      | jq -r 'select(.reason == "compiler-artifact" and .target.name == "lifefs-live" and .executable != null) | .executable')
    if [ "$(grep -c . <<<"$kit")" -ne 1 ] || [ ! -x "$kit" ]; then
      echo "just live: cargo reported no single kit binary for lifefs-live (got: ${kit:-none}). A build.target list builds one per target." >&2
      exit 1
    fi
    exec "$kit" "$@"
