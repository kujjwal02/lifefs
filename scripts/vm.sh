#!/usr/bin/env bash
# Run a command for one worktree on afk-agents: scripts/vm.sh <worktree-dir> <command...>
# Syncs the worktree to ~/lifefs-wt/<name> and runs the command there, with its own
# CARGO_TARGET_DIR and database lifefs_<name>. The VM copy keeps its own git index, so
# scripts that list tracked files work. Files the VM generates (lockfiles, .sqlx, openapi.json)
# come back to the worktree.
set -euo pipefail
wt=$(cd "$1" && pwd); shift
name=$(basename "$wt" | tr -c 'a-z0-9\n' '_')
# Local-only ignores (.git/info/exclude) must not reach the VM, where its fresh index would track them.
excludes="$(cd "$wt" && cd "$(git rev-parse --git-common-dir)" && pwd)/info/exclude"
ssh afk-agents "mkdir -p ~/lifefs-wt ~/lifefs-wt-target"
rsync -az --delete --exclude-from="$excludes" --exclude target/ --exclude node_modules/ --exclude .git \
  --exclude .scratch/ "$wt"/ "afk-agents:lifefs-wt/$name/"
db="lifefs_$name"
ssh afk-agents "docker exec lifefs-dev-postgres-1 psql -U lifefs -d lifefs -tAc \"select 1 from pg_database where datname='$db'\" | grep -q 1 \
  || docker exec lifefs-dev-postgres-1 createdb -U lifefs $db"
cmd=$(printf '%q ' "$@")
# Compile-time query checks use the committed .sqlx cache, as CI will. Pass SQLX_OFFLINE=false to check live.
offline="${SQLX_OFFLINE:-true}"
# sccache, when installed, shares compiled dependencies across worktrees.
ssh afk-agents "cd ~/lifefs-wt/$name && { [ -d .git ] || { rm -f .git; git init -q; }; } && git add -A \
  && export PATH=\$HOME/.cargo/bin:\$HOME/.bun/bin:\$HOME/.local/bin:\$PATH \
  && { command -v sccache >/dev/null && export RUSTC_WRAPPER=sccache || true; } \
  && { [ -d node_modules ] || bun install --frozen-lockfile >/dev/null; } \
  && export SQLX_OFFLINE=$offline CARGO_TARGET_DIR=~/lifefs-wt-target/$name \
  DATABASE_URL=postgres://lifefs@127.0.0.1:54329/$db && $cmd" || status=$?
rsync -az -m --include='*/' --include='Cargo.lock' --include='tools/oracle/Cargo.lock' --include='.sqlx/***' \
  --include='openapi.json' --exclude='target/' --exclude='node_modules/' --exclude='*' \
  "afk-agents:lifefs-wt/$name/" "$wt"/
exit "${status:-0}"
