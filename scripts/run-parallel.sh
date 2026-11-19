#!/usr/bin/env bash
# Run just recipes at the same time: scripts/run-parallel.sh <recipe>...
# Prints the full output of every recipe, then one line per recipe with its time.
# Exits 1 when any recipe fails. Each recipe has a time limit (RUN_PARALLEL_LIMIT_S, default 1800).
set -uo pipefail
limit="${RUN_PARALLEL_LIMIT_S:-1800}"
just_bin="${JUST:-just}"
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

# A recipe with no time limit could hang the gate, so a missing timeout is an error, not a skip.
if command -v timeout >/dev/null; then limiter=(timeout "$limit")
elif command -v gtimeout >/dev/null; then limiter=(gtimeout "$limit")
else
  echo "run-parallel.sh needs timeout: brew install coreutils (macOS), apt install coreutils (Linux)" >&2
  exit 1
fi

for recipe in "$@"; do
  (
    started=$SECONDS
    "${limiter[@]}" "$just_bin" "$recipe" >"$dir/$recipe.out" 2>&1
    echo $? >"$dir/$recipe.status"
    echo $((SECONDS - started)) >"$dir/$recipe.seconds"
  ) &
done
wait

failed=0
for recipe in "$@"; do
  echo "=== $recipe ==="
  cat "$dir/$recipe.out"
done
for recipe in "$@"; do
  status=$(cat "$dir/$recipe.status")
  [ "$status" = 0 ] && verdict=ok || { verdict="FAILED (exit $status)"; failed=1; }
  printf '%-28s %5ss  %s\n' "$recipe" "$(cat "$dir/$recipe.seconds")" "$verdict"
done
exit "$failed"
