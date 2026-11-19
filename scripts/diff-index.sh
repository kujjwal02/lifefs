#!/usr/bin/env bash
# Compare a committed path with generated output: scripts/diff-index.sh <tracked-path> <generated-path>
# The tracked side is read from the git index, not the working tree, so a step that rewrote the
# working tree cannot hide a stale committed file. A file or folder is accepted; a folder also
# fails on files present on only one side.
set -euo pipefail
tracked=$1
generated=$2
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
git ls-files -z -- "$tracked" | xargs -0 git checkout-index --prefix="$dir/" --
if [ ! -e "$dir/$tracked" ]; then
  echo "$tracked has no file in the git index" >&2
  exit 1
fi
if ! diff -ru "$dir/$tracked" "$generated"; then
  echo "$tracked (as staged) differs from the generated output. Regenerate it, then git add it." >&2
  exit 1
fi
