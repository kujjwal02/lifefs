#!/usr/bin/env bash
# Builds the two helper binaries and copies them to `binaries/<name>-<target triple>`, where
# Tauri's `externalBin` takes them into `Contents/MacOS/` of the bundle and signs them with the
# app. `cargo tauri build` runs it as part of `beforeBuildCommand` and sets the two variables.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
triple="${TAURI_ENV_TARGET_TRIPLE:-$(rustc -vV | awk '/^host:/ {print $2}')}"
profile_flag=(--release)
profile_dir=release
if [ "${TAURI_ENV_DEBUG:-false}" = "true" ]; then
  profile_flag=()
  profile_dir=debug
fi

cargo build "${profile_flag[@]}" --target "$triple" \
  -p lifefs-capture-helper --bin lifefs-capture \
  -p lifefs-desktop-jobs --bin lifefs-jobs
target_dir="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
mkdir -p "$here/binaries"
for name in lifefs-capture lifefs-jobs; do
  cp "$target_dir/$triple/$profile_dir/$name" "$here/binaries/$name-$triple"
done
