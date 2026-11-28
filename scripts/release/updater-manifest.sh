#!/usr/bin/env bash
# Prints the latest.json the app's updater reads from the latest GitHub release.
# Usage: updater-manifest.sh <version> <updater package>. The package's .sig file sits next to it.
set -euo pipefail

usage="usage: updater-manifest.sh <version> <updater package>"
version="${1:?$usage}"
package="${2:?$usage}"

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# shellcheck source=scripts/release/config.sh
source scripts/release/config.sh
require_release_repository

[ -f "$package.sig" ] || fail "$package.sig is missing. The updater key signs the package during the build"
releases="https://github.com/$release_repository/releases"
jq -n \
  --arg version "$version" \
  --arg notes "$releases/tag/$(release_tag "$version")" \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg signature "$(<"$package.sig")" \
  --arg url "$releases/download/$(release_tag "$version")/$(basename "$package")" \
  '{version: $version, notes: $notes, pub_date: $pub_date,
    platforms: {"darwin-aarch64": {signature: $signature, url: $url}}}'
