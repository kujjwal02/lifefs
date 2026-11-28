#!/bin/sh
# Installs or upgrades lifefs from a GitHub release.
# Usage: curl -fsSL https://github.com/@RELEASE_REPOSITORY@/releases/latest/download/install.sh | sh
# Set LIFEFS_VERSION=0.1.0 to pick a release; the default is the latest.
# curl sets no quarantine flag, so macOS opens the app without the "Apple could not verify" prompt
# that a browser download gets.
#
# `scripts/release/bundle.sh` writes the repository name over the @...@ name and puts the script
# among the release files. The copy in the source tree does not run.
set -eu

repo="@RELEASE_REPOSITORY@"
app_name="lifefs"
bundle_identifier="app.lifefs.desktop"
install_dir=/Applications

fail() {
  echo "error: $*" >&2
  exit 1
}

# A native messaging host that Chrome started runs from the same bundle and is not the app.
is_app_running() {
  [ "$(osascript -e "application id \"$bundle_identifier\" is running" 2>/dev/null)" = true ]
}

# The whole script sits in a function, so a download cut short by the pipe runs nothing.
main() {
  case "$repo" in
    @*) fail "this copy has no release repository. Use install.sh from a lifefs release." ;;
  esac
  [ "$(uname -s)" = Darwin ] || fail "lifefs runs on macOS only."
  [ "$(uname -m)" = arm64 ] || fail "releases are built for Apple silicon only."
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 15 ] || fail "lifefs needs macOS 15 or later."
  [ -w "$install_dir" ] || fail "$install_dir is not writable by $(id -un). Use an admin account."

  version=${LIFEFS_VERSION:-}
  if [ -z "$version" ]; then
    version=$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest" |
      sed -n 's/.*"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$version" ] || fail "could not read the latest release from GitHub."
  fi

  dmg="${app_name}_${version}_aarch64.dmg"
  base_url="https://github.com/$repo/releases/download/v$version"
  work=$(mktemp -d)
  mount_dir="$work/mount"
  trap 'hdiutil detach -quiet "$mount_dir" 2>/dev/null || true; rm -rf "$work"' EXIT

  echo "Downloading lifefs $version"
  curl -fL --progress-bar -o "$work/$dmg" "$base_url/$dmg"
  curl -fsSL -o "$work/$dmg.sha256" "$base_url/$dmg.sha256"
  (cd "$work" && shasum -a 256 -c "$dmg.sha256" >/dev/null) ||
    fail "the download does not match its SHA-256 checksum."

  # The app allows one instance, so a running copy would make the new one exit at launch. A quit
  # also stops the app's server and its Postgres, which takes longer than the window closing.
  if is_app_running; then
    echo "Quitting the running copy"
    osascript -e "tell application id \"$bundle_identifier\" to quit" >/dev/null 2>&1 || true
    waited_s=0
    while is_app_running && [ "$waited_s" -lt 30 ]; do
      sleep 1
      waited_s=$((waited_s + 1))
    done
    is_app_running && fail "lifefs is still running. Quit it from the menu bar and run this again."
  fi

  mkdir "$mount_dir"
  hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mount_dir" "$work/$dmg" 2>/dev/null ||
    fail "could not open $dmg."
  rm -rf "${install_dir:?}/$app_name.app"
  ditto "$mount_dir/$app_name.app" "$install_dir/$app_name.app"

  echo "Installed lifefs $version in $install_dir"
  open "$install_dir/$app_name.app"
  echo "Next: https://github.com/$repo/blob/main/docs/install.md#first-time-setup"
}

main "$@"
