#!/usr/bin/env bash
# Publishes a release from this Mac, for a pushed tag the Release workflow did not take. The
# workflow is the publisher of every tag it runs on, so check refuses a tag it runs or ran on.
# Usage: publish.sh check | upload | cask
#   check   stops unless the release can go out from this commit
#   upload  creates the GitHub release from <target>/dist, then runs cask
#   cask    points the Homebrew cask at the release. Run it alone if upload stopped at this step
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# shellcheck source=scripts/release/config.sh
source scripts/release/config.sh
require_release_repository

owner="${release_repository%%/*}"
# The active gh account may be another account with no access to these repositories.
GH_TOKEN="${GH_TOKEN:-$(gh auth token --user "$owner")}"
export GH_TOKEN

version="$(release_version)"
tag="$(release_tag "$version")"
dmg="$(dmg_name "$version")"
dist="$(target_directory)/dist"

check() {
  [ -z "$(git status --porcelain)" ] || fail "the working tree has changes"
  git fetch --quiet origin main --tags
  git merge-base --is-ancestor HEAD origin/main || fail "HEAD is not on origin/main"
  [ "$(git rev-parse "$tag^{commit}" 2>/dev/null)" = "$(git rev-parse HEAD)" ] ||
    fail "tag $tag does not point at HEAD. Push it first: git tag $tag && git push origin $tag"
  [ -n "$(git ls-remote --tags origin "refs/tags/$tag")" ] ||
    fail "tag $tag is not on origin. Push it first: git push origin $tag"
  local view_error
  if view_error="$(gh release view "$tag" --repo "$release_repository" 2>&1 >/dev/null)"; then
    fail "release $tag already exists"
  fi
  [ "$view_error" = "release not found" ] || fail "cannot read release $tag: $view_error"
  local workflow_runs
  # A release repository with no Release workflow has no run that could publish the tag.
  if ! workflow_runs="$(gh run list --repo "$release_repository" --workflow release.yml \
    --branch "$tag" --json status,conclusion \
    --jq '[.[] | select(.status != "completed" or .conclusion == "success")] | length' 2>&1)"; then
    case "$workflow_runs" in
      *"could not find any workflows"*) workflow_runs=0 ;;
      *) fail "cannot read the Release workflow runs: $workflow_runs" ;;
    esac
  fi
  [ "$workflow_runs" = 0 ] ||
    fail "the Release workflow runs or ran for $tag and publishes it. To publish from this Mac, cancel that run first: gh run cancel"
}

# Git over https takes the same GH_TOKEN as gh, through gh's credential helper for this command
# only, so the user's git config is left as it is.
tap_git() {
  git -c credential.helper= -c 'credential.helper=!gh auth git-credential' "$@"
}

upload() {
  local file
  for file in "$dmg" "$dmg.sha256" "$(updater_package_name "$version")" \
    "$(updater_package_name "$version").sig" latest.json install.sh; do
    [ -f "$dist/$file" ] || fail "$dist/$file is missing. Run just release first"
  done
  # latest.json names this version, so a stale dist folder cannot go out under a new tag.
  [ "$(jq -r .version "$dist/latest.json")" = "$version" ] ||
    fail "$dist/latest.json is not for $version. Run just release again"
  gh release create "$tag" "$dist"/* --repo "$release_repository" --verify-tag \
    --title "$app_name $version" --generate-notes
  cask
}

cask() {
  local dmg_checksum dmg_sha256 tap_dir cask_file account_id
  # A later local build overwrites dist, so the published checksum is the one to trust.
  dmg_checksum="$(gh release download "$tag" --repo "$release_repository" --pattern "$dmg.sha256" --output -)"
  dmg_sha256="${dmg_checksum%% *}"
  [ "${#dmg_sha256}" = 64 ] || fail "release $tag has no SHA-256 for $dmg"
  tap_dir="$(mktemp -d)"
  # shellcheck disable=SC2064  # the folder name is fixed now; the trap must not read it later
  trap "rm -rf '$tap_dir'" EXIT
  tap_git clone --quiet "https://github.com/$tap_repository.git" "$tap_dir"
  cask_file="$tap_dir/Casks/lifefs.rb"
  mkdir -p "$tap_dir/Casks"
  sed \
    -e "s|@VERSION@|$version|g" \
    -e "s|@DMG_SHA256@|$dmg_sha256|g" \
    -e "s|@RELEASE_REPOSITORY@|$release_repository|g" \
    scripts/release/lifefs.rb >"$cask_file"
  git -C "$tap_dir" add Casks/lifefs.rb
  if git -C "$tap_dir" diff --cached --exit-code --quiet; then
    echo "release: the cask already points at $version"
    return
  fi
  account_id="$(gh api "users/$owner" -q .id)"
  git -C "$tap_dir" -c user.name="$owner" \
    -c user.email="$account_id+$owner@users.noreply.github.com" \
    commit --quiet -m "lifefs $version"
  tap_git -C "$tap_dir" push --quiet
}

case "${1:-}" in
  check) check ;;
  upload) upload ;;
  cask) cask ;;
  *) fail "usage: publish.sh check | upload | cask" ;;
esac
