#!/usr/bin/env bash
# Builds the release files into <target>/dist: the signed DMG and its checksum, the signed updater
# package and its signature, latest.json and install.sh. It uploads nothing.
# Usage: bundle.sh. `just release-bundle` runs it; `just signing-cert` comes first, once.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# shellcheck source=scripts/release/config.sh
source scripts/release/config.sh
require_release_repository
version="$(release_version)"

[ "$(uname -s)-$(uname -m)" = "Darwin-arm64" ] ||
  fail "the bundle builds on an Apple silicon Mac only: stage-pgvector.sh pins that Postgres archive"

# Tauri takes the key itself or the path of its file, so the key never passes through this shell.
export TAURI_SIGNING_PRIVATE_KEY="${TAURI_SIGNING_PRIVATE_KEY:-$updater_key_file}"
if [ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD+set}" ]; then
  [ -f "$updater_key_password_file" ] ||
    fail "no updater key password. Set TAURI_SIGNING_PRIVATE_KEY_PASSWORD or write $updater_key_password_file"
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$(<"$updater_key_password_file")"
fi
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD
if [ "$TAURI_SIGNING_PRIVATE_KEY" = "$updater_key_file" ] && [ ! -f "$updater_key_file" ]; then
  fail "no updater key. Set TAURI_SIGNING_PRIVATE_KEY or put the key at $updater_key_file"
fi

# -v lists trusted certificates only. codesign matches a name as a substring, and "lifefs Dev"
# shares one with other lifefs certificates, so sign by hash.
identity="$(security find-identity -v -p codesigning |
  awk -v name="\"$signing_identity_name\"" 'index($0, name) {print $2; exit}')"
[ -n "$identity" ] ||
  fail "no trusted \"$signing_identity_name\" code-signing certificate. Run just signing-cert, or set LIFEFS_SIGNING_IDENTITY"

target="$(target_directory)"
bundle="$target/release/bundle"
dist="$target/dist"

# The repository's tauri.conf.json carries no update address. The release build gets it here, from
# the one repository name.
endpoint_config="$target/release-updater.conf.json"
mkdir -p "$target"
jq -n --arg endpoint "https://github.com/$release_repository/releases/latest/download/latest.json" \
  '{plugins: {updater: {endpoints: [$endpoint]}}}' >"$endpoint_config"

bun install --frozen-lockfile >/dev/null
rm -rf "$bundle"
(cd apps/desktop && APPLE_SIGNING_IDENTITY="$identity" cargo tauri build --bundles app,dmg \
  --config src-tauri/tauri.bundle.conf.json \
  --config src-tauri/tauri.release.conf.json \
  --config "$endpoint_config")

app="$bundle/macos/$app_name.app"
codesign --verify --strict --deep "$app"
# Each file the app looks for at run time. A bundle without one starts and then fails later.
for needed in \
  Contents/MacOS/lifefs-desktop \
  Contents/MacOS/lifefs-server \
  Contents/MacOS/lifefs-jobs \
  Contents/MacOS/lifefs-capture \
  Contents/Frameworks/vector.dylib \
  Contents/Resources/pgvector/vector.control \
  Contents/Resources/notices/pgvector-LICENSE \
  Contents/Resources/notices/postgresql/LICENSE \
  Contents/Resources/notices/extension-LICENSE-transcriptonic \
  Contents/Resources/extension/manifest.json \
  Contents/Resources/extension/background.js; do
  [ -f "$app/$needed" ] || fail "the bundle lacks $needed"
done
bundled_version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")"
[ "$bundled_version" = "$version" ] || fail "the bundle has version $bundled_version, expected $version"

rm -rf "$dist"
mkdir -p "$dist"
dmg="$(dmg_name "$version")"
package="$(updater_package_name "$version")"
cp "$bundle/dmg/$dmg" "$dist/$dmg"
cp "$bundle/macos/$app_name.app.tar.gz" "$dist/$package"
cp "$bundle/macos/$app_name.app.tar.gz.sig" "$dist/$package.sig"
scripts/release/updater-manifest.sh "$version" "$dist/$package" >"$dist/latest.json"
(cd "$dist" && shasum -a 256 "$dmg" >"$dmg.sha256")
sed "s|@RELEASE_REPOSITORY@|$release_repository|g" scripts/release/install.sh >"$dist/install.sh"
# The DMG holds the app. A second copy left in target/ shows up in Spotlight and Launch Services.
rm -rf "$bundle/macos"
echo "release files for $version: $dist"
ls -1 "$dist"
