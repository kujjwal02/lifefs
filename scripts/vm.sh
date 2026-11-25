#!/usr/bin/env bash
# Run a command for one worktree on afk-agents: scripts/vm.sh <worktree-dir> <command...>
# Syncs the worktree to ~/lifefs-wt/<name> and runs the command there, with its own
# target directory and database lifefs_<name>. The VM copy keeps its own git index, so
# scripts that list tracked files work. Files the VM generates (lockfiles, .sqlx, openapi.json and
# the generated TypeScript folders) come back to the worktree.
set -euo pipefail
wt=$(cd "$1" && pwd); shift
name=$(basename "$wt" | tr -c 'a-z0-9\n' '_')
# Local-only ignores (.git/info/exclude) must not reach the VM, where its fresh index would track them.
excludes="$(cd "$wt" && cd "$(git rev-parse --git-common-dir)" && pwd)/info/exclude"
ssh afk-agents "mkdir -p ~/lifefs-wt ~/lifefs-wt-target"
# The VM target dir comes from a VM-only .cargo/local.toml, never from CARGO_TARGET_DIR: sccache hashes
# every CARGO_* variable, so the variable made each worktree's cache keys differ and no dependency hit.
# A Mac worktree from `just worktree` holds only its target dir and the sccache wrapper in local.toml,
# which the VM sets itself. Any other local cargo setting would not reach the VM, so it is refused.
# The tracked .cargo/config.toml goes to the VM with the source, even where an older `just worktree`
# put /.cargo/ in the local excludes.
if [ -e "$wt/.cargo" ]; then
  extra=$(find "$wt/.cargo" -mindepth 1 ! -name config.toml ! -name local.toml; [ ! -e "$wt/.cargo/local.toml" ] || grep -vE '^(\[build\]|target-dir = ".*"|rustc-wrapper = "sccache")?$' "$wt/.cargo/local.toml" || true)
  [ -z "$extra" ] || { echo "vm.sh: $wt/.cargo holds settings the VM would not get: $extra" >&2; exit 1; }
fi
rsync -az --delete --include /.cargo/ --include /.cargo/config.toml \
  --exclude-from="$excludes" --exclude target/ --exclude node_modules/ --exclude .git \
  --exclude .scratch/ --exclude /.cargo/local.toml "$wt"/ "afk-agents:lifefs-wt/$name/"
db="lifefs_$name"
ssh afk-agents "docker exec lifefs-dev-postgres-1 psql -U lifefs -d lifefs -tAc \"select 1 from pg_database where datname='$db'\" | grep -q 1 \
  || docker exec lifefs-dev-postgres-1 createdb -U lifefs $db"
cmd=$(printf '%q ' "$@")
# Compile-time query checks use the committed .sqlx cache, as CI will. Pass SQLX_OFFLINE=false to check live.
offline="${SQLX_OFFLINE:-true}"
# sccache, when installed, shares compiled dependencies across worktrees.
ssh afk-agents "cd ~/lifefs-wt/$name && { [ -d .git ] || { rm -f .git; git init -q; }; } \
  && mkdir -p .cargo && printf '[build]\\ntarget-dir = \"%s\"\\n' \"\$HOME/lifefs-wt-target/$name\" > .cargo/local.toml \
  && git add -A \
  && export PATH=\$HOME/.cargo/bin:\$HOME/.bun/bin:\$HOME/.local/bin:\$PATH \
  && { command -v sccache >/dev/null && export RUSTC_WRAPPER=sccache || true; } \
  && { [ -d node_modules ] || bun install --frozen-lockfile >/dev/null; } \
  && export SQLX_OFFLINE=$offline \
  DATABASE_URL=postgres://lifefs@127.0.0.1:54329/$db && $cmd" || status=$?
rsync -az -m --include='*/' --include='Cargo.lock' --include='tools/oracle/Cargo.lock' --include='.sqlx/***' \
  --include='openapi.json' --include='packages/api-client/src/gen/***' --include='apps/extension/src/gen/***' --exclude='target/' --exclude='node_modules/' --exclude='*' \
  "afk-agents:lifefs-wt/$name/" "$wt"/
exit "${status:-0}"
