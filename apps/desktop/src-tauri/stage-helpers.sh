#!/usr/bin/env bash
# Builds the helper binaries and the app's own server, and copies them to
# `binaries/<name>-<target triple>`, where Tauri's `externalBin` takes them into `Contents/MacOS/` of
# the bundle and signs them with the app. Then `stage-pgvector.sh` builds the server's pgvector.
# `cargo tauri build` runs it as part of `beforeBuildCommand` and sets the two variables.
# `just dev` runs it with `TAURI_ENV_DEBUG=true` before `cargo tauri dev`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
host="$(rustc -vV | awk '/^host:/ {print $2}')"
triple="${TAURI_ENV_TARGET_TRIPLE:-$host}"
profile_flag=(--release)
profile_dir=release
if [ "${TAURI_ENV_DEBUG:-false}" = "true" ]; then
  profile_flag=()
  profile_dir=debug
fi

# A host build goes to the shared `target/<profile>`, where the rest of the workspace already
# built the dependencies. `--target` would build all of them again in `target/<triple>/`.
target_flag=()
target_subdir=""
if [ "$triple" != "$host" ]; then
  target_flag=(--target "$triple")
  target_subdir="$triple/"
fi
cargo build ${profile_flag[@]+"${profile_flag[@]}"} ${target_flag[@]+"${target_flag[@]}"} \
  -p lifefs-capture-helper --bin lifefs-capture \
  -p lifefs-desktop-jobs --bin lifefs-jobs \
  -p lifefs-server --bin lifefs-server
target_dir="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
mkdir -p "$here/binaries"
for name in lifefs-capture lifefs-jobs lifefs-server; do
  cp "$target_dir/$target_subdir$profile_dir/$name" "$here/binaries/$name-$triple"
done
"$here/stage-pgvector.sh"
