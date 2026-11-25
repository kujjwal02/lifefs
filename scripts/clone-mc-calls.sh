#!/usr/bin/env bash
# Clones meeting-capture's call folders into the lifefs desktop app's calls folder, so the app can
# serve their media by folder name. APFS clones share blocks with the source, so the copy costs no
# extra disk until either side changes.
#
#   scripts/clone-mc-calls.sh [--apply] [--identifier <id>] [--source <dir>] [--dest <dir>]
#
# Without --apply it is a dry run: it lists what it would clone and the total size.
# --identifier picks the app folder under ~/Library/Application Support (default
# app.lifefs.dev.desktop). --source reads another calls folder, such as a backup. --dest replaces
# the whole destination path, for test runs.
#
# The source is only read. A folder whose name already exists in the destination is skipped, so a
# second run clones only what is new.
set -euo pipefail

is_apply=false
identifier="app.lifefs.dev.desktop"
source_dir="$HOME/Library/Application Support/com.ujjwalkumar.meetingcapture/calls"
dest_override=""

usage() {
  echo "usage: $0 [--apply] [--identifier <id>] [--source <dir>] [--dest <dir>]" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --apply) is_apply=true; shift ;;
    --identifier) [ $# -ge 2 ] || usage; identifier="$2"; shift 2 ;;
    --source) [ $# -ge 2 ] || usage; source_dir="$2"; shift 2 ;;
    --dest) [ $# -ge 2 ] || usage; dest_override="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; usage ;;
  esac
done

dest_dir="${dest_override:-$HOME/Library/Application Support/$identifier/calls}"
partial_suffix=".partial-clone"

if [ ! -d "$source_dir" ]; then
  echo "source does not exist: $source_dir" >&2
  exit 1
fi
source_real="$(cd "$source_dir" && pwd -P)"

# The destination may not exist yet in a dry run, so resolve its nearest existing ancestor and
# append the missing tail. Symlinks in that ancestor must still be followed for the check below.
resolve_path() {
  local path="$1" tail=""
  while [ ! -d "$path" ]; do
    tail="/$(basename "$path")$tail"
    path="$(dirname "$path")"
  done
  echo "$(cd "$path" && pwd -P)$tail"
}
dest_real="$(resolve_path "$dest_dir")"

# Cloning into the source would make the source grow while it is walked, and would write under a
# folder this script promises only to read.
case "$dest_real/" in
  "$source_real/"*)
    echo "destination $dest_real is inside source $source_real; refusing" >&2
    exit 1
    ;;
esac

# Across volumes `cp -c` silently makes full copies, which would double the disk the media uses.
existing_dest="$dest_dir"
while [ ! -d "$existing_dest" ]; do
  existing_dest="$(dirname "$existing_dest")"
done
if [ "$(stat -f %d "$source_real")" != "$(stat -L -f %d "$existing_dest")" ]; then
  echo "destination $dest_real is on another volume than source $source_real, so APFS cannot clone; refusing" >&2
  exit 1
fi

file_count() {
  find "$1" -type f | wc -l | tr -d ' '
}

byte_count() {
  find "$1" -type f -exec stat -f %z {} + | awk '{ sum += $1 } END { printf "%d\n", sum }'
}

echo "source: $source_real"
echo "destination: $dest_real"
if [ "$is_apply" = true ]; then
  echo "mode: apply"
else
  echo "mode: dry run (pass --apply to clone)"
fi

# A *.partial-clone folder is only ever made by this script, so one left over is from an
# interrupted run and is safe to remove.
if [ -d "$dest_dir" ]; then
  while IFS= read -r -d '' leftover; do
    if [ "$is_apply" = true ]; then
      echo "removing leftover $leftover"
      rm -rf "$leftover"
    else
      echo "would remove leftover $leftover"
    fi
  done < <(find "$dest_dir" -mindepth 1 -maxdepth 1 -type d -name "*$partial_suffix" -print0)
fi

if [ "$is_apply" = true ]; then
  mkdir -p "$dest_dir"
fi

cloned=0
skipped=0
failed=0
total_kb=0

summary() {
  if [ "$is_apply" = true ]; then
    echo "cloned: $cloned, skipped: $skipped, failed: $failed, size: ${total_kb} KB"
  else
    echo "would clone: $cloned, skipped (destination exists): $skipped, failed: $failed, size: ${total_kb} KB ($((total_kb / 1024)) MB)"
  fi
}

for source_call in "$source_dir"/*; do
  [ -d "$source_call" ] || continue
  name="$(basename "$source_call")"
  target="$dest_dir/$name"
  if [ -e "$target" ] || [ -L "$target" ]; then
    skipped=$((skipped + 1))
    continue
  fi

  size_kb="$(du -sk "$source_call" | cut -f1)"
  total_kb=$((total_kb + size_kb))

  if [ "$is_apply" = false ]; then
    echo "would clone $name (${size_kb} KB)"
    cloned=$((cloned + 1))
    continue
  fi

  echo "cloning $name (${size_kb} KB)"
  # The clone lands under a temporary name and is renamed only once complete and checked, so an
  # interrupted run never leaves a half folder under a name the app would serve.
  partial="$target$partial_suffix"
  if ! cp -c -R -p "$source_call" "$partial"; then
    rm -rf "$partial"
    failed=$((failed + 1))
    echo "clone failed: $name" >&2
    summary
    exit 1
  fi

  source_files="$(file_count "$source_call")"
  copy_files="$(file_count "$partial")"
  source_bytes="$(byte_count "$source_call")"
  copy_bytes="$(byte_count "$partial")"
  if [ "$source_files" != "$copy_files" ] || [ "$source_bytes" != "$copy_bytes" ]; then
    rm -rf "$partial"
    failed=$((failed + 1))
    echo "copy differs from source for $name: files $copy_files of $source_files, bytes $copy_bytes of $source_bytes" >&2
    summary
    exit 1
  fi

  mv "$partial" "$target"
  cloned=$((cloned + 1))
done

summary
