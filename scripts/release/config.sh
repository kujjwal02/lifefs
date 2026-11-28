#!/usr/bin/env bash
# The names every release script shares. The scripts source this file; nothing runs it.
# shellcheck shell=bash
# shellcheck disable=SC2034  # the scripts that source this file read the names

# The GitHub repository that holds the releases, as "<owner>/<name>". The updater address, the
# install script, latest.json and the Homebrew cask all come from this one name. It is empty
# until the repository exists: write the name between the quotes, or set
# LIFEFS_RELEASE_REPOSITORY (the Release workflow does).
release_repository="${LIFEFS_RELEASE_REPOSITORY:-}"

# The Homebrew tap that holds Casks/lifefs.rb. Empty means "<owner>/homebrew-tap".
tap_repository="${LIFEFS_TAP_REPOSITORY:-}"

# The code-signing certificate's common name. `just signing-cert` creates a self-signed one with
# this name. A "Developer ID Application: ..." name works too, and Tauri then notarises when the
# APPLE_API_ISSUER, APPLE_API_KEY and APPLE_API_KEY_PATH variables are set.
signing_identity_name="${LIFEFS_SIGNING_IDENTITY:-lifefs Release}"

# The updater key pair's private half and its password. The public half is `plugins.updater.pubkey`
# in apps/desktop/src-tauri/tauri.conf.json. TAURI_SIGNING_PRIVATE_KEY and
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD replace the two files.
updater_key_file="$HOME/.tauri/lifefs-updater.key"
updater_key_password_file="$HOME/.tauri/lifefs-updater.key.password"

app_name="lifefs"
desktop_package="lifefs-desktop"
desktop_config="apps/desktop/src-tauri/tauri.conf.json"

fail() {
  echo "release: $1" >&2
  exit 1
}

require_release_repository() {
  case "$release_repository" in
    */*) ;;
    *) fail "no release repository. Write \"<owner>/<name>\" into release_repository in scripts/release/config.sh, or set LIFEFS_RELEASE_REPOSITORY" ;;
  esac
  if [ -z "$tap_repository" ]; then
    tap_repository="${release_repository%%/*}/homebrew-tap"
  fi
}

# The workspace version, which must also be the version in tauri.conf.json: the bundle takes its
# version from that file and the updater compares against it.
release_version() {
  local version config_version
  version="$(cargo metadata --no-deps --format-version 1 |
    jq -r --arg package "$desktop_package" '.packages[] | select(.name == $package) | .version')"
  [ -n "$version" ] || fail "cargo metadata names no package $desktop_package"
  [ "$version" != "0.0.0" ] || fail "the workspace version is 0.0.0. Set the release version in Cargo.toml and $desktop_config"
  # The bundled extension's manifest takes this version, and Chrome loads only digits and dots.
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
    fail "version $version has a pre-release or build suffix. Chrome refuses it in the extension manifest; use MAJOR.MINOR.PATCH"
  config_version="$(jq -r .version "$desktop_config")"
  [ "$config_version" = "$version" ] ||
    fail "$desktop_config has version $config_version, Cargo.toml has $version. Make them equal"
  printf '%s\n' "$version"
}

release_tag() { printf 'v%s\n' "$1"; }
dmg_name() { printf '%s_%s_aarch64.dmg\n' "$app_name" "$1"; }
updater_package_name() { printf '%s_%s_aarch64.app.tar.gz\n' "$app_name" "$1"; }

target_directory() {
  cargo metadata --no-deps --format-version 1 | jq -r .target_directory
}
