#!/usr/bin/env bash
# The steps process-compose.yaml runs for `just dev`: scripts/dev-stack.sh <config|server|tokens|desktop>
#
# The dev stack keeps its own state in LIFEFS_DEV_DIR (default ~/.config/lifefs-devbuild): the server
# config, the secrets key, both desktop tokens and a Chrome profile. It never reads or writes
# ~/.config/lifefs, which belongs to the live server on 127.0.0.1:7420.
set -euo pipefail

dev_dir="${LIFEFS_DEV_DIR:-$HOME/.config/lifefs-devbuild}"
# The folder goes into TOML strings unescaped.
case "$dev_dir" in
  *'"'* | *\\*) echo "LIFEFS_DEV_DIR must not hold a quote or a backslash: $dev_dir" >&2; exit 2 ;;
esac
database_url="postgres://lifefs@127.0.0.1:54329/lifefs"
listen_addr="127.0.0.1:7421"
log_dir="$HOME/Library/Application Support/app.lifefs.dev.desktop/logs"
target_dir="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
# The sqlx macros check against the committed .sqlx cache. Online they would read the dev
# database, which has no tables until the server first migrates it.
export SQLX_OFFLINE=true

# The secrets key and the server config, once. A config already there is kept as the user left it.
config() {
  mkdir -p "$dev_dir" "$log_dir"
  chmod 700 "$dev_dir"
  if [ ! -e "$dev_dir/secrets.key" ]; then
    DATABASE_URL="$database_url" cargo run --quiet --locked -p lifefs-cli -- \
      secrets init-key "$dev_dir/secrets.key"
  fi
  if [ ! -e "$dev_dir/server.toml" ]; then
    cat >"$dev_dir/server.toml" <<EOF
listen_addr = "$listen_addr"
secrets_key_path = "$dev_dir/secrets.key"

[database]
kind = "external"
url = "$database_url"

[logs]
sink = "daily_files"
dir = "$log_dir"

[worker]
poll_interval_ms = 2000
EOF
  fi
  # A config from before the `[database]` table names the database in a top-level `database_url`,
  # which the server refuses. Move it into the table; the rest stays as the user left it.
  if grep -q '^database_url *=' "$dev_dir/server.toml"; then
    perl -0pi -e 's/^database_url *= *(\S.*)\n//m and $_ .= "\n[database]\nkind = \"external\"\nurl = $1\n"' \
      "$dev_dir/server.toml"
    echo "dev config: moved database_url into a [database] table"
  fi
  echo "dev config: $dev_dir/server.toml"
}

# The server on the dev database and its port, with the dev config.
server() {
  exec cargo run --quiet --locked -p lifefs-server -- serve --config "$dev_dir/server.toml"
}

# A device token and a main window token on the dev database, once, then the notes folder on every
# run. The server must be up, so the migrations that hold the tokens table have run.
tokens() {
  local scope file
  for scope in device main_window; do
    file="$dev_dir/${scope//_/-}.token"
    if [ ! -e "$file" ]; then
      DATABASE_URL="$database_url" cargo run --quiet --locked -p lifefs-cli -- \
        tokens issue --scope "$scope" --name "dev-$scope" --write-to "$file"
    fi
  done
  dev_notes_folder
  echo "dev tokens and notes folder: $dev_dir"
}

# The notes setting lives in the dev database and defaults to ~/Documents/lifefs/Meetings, the live
# server's folder. Checked on every run, since a reset database or a failed earlier run leaves the
# default, and a dev note there could replace a live one of the same name.
dev_notes_folder() {
  local folder="$dev_dir/notes" current
  mkdir -p "$folder"
  # The header comes through a file descriptor, so the token never shows in the process list.
  current="$(curl --fail --silent --show-error "http://$listen_addr/settings/notes" \
    --header @<(printf 'Authorization: Bearer %s\n' "$(<"$dev_dir/device.token")") | jq -r .folder)"
  if [ "$current" != "$folder" ]; then
    curl --fail --silent --show-error --request PUT "http://$listen_addr/settings/notes" \
      --header @<(printf 'Authorization: Bearer %s\n' "$(<"$dev_dir/device.token")") \
      --header 'Content-Type: application/json' \
      --data "$(jq -n --arg folder "$folder" '{folder: $folder}')" >/dev/null
  fi
}

# The helpers the app spawns, the dev native host manifest, then the app with Vite hot reload.
desktop() {
  # `cargo tauri dev` refuses to build while the helpers its `externalBin` names are missing, and
  # its `beforeDevCommand` cannot stage them: it gives up on the Vite URL after 180 s.
  TAURI_ENV_DEBUG=true apps/desktop/src-tauri/stage-helpers.sh
  cargo build --quiet --locked -p lifefs-desktop --bin lifefs-desktop
  # The manifest goes in a Chrome user data dir of its own, so the installed app keeps the
  # default one. A debug build in host mode writes the dev app's outbox.
  local profile="$dev_dir/chrome-profile"
  "$target_dir/debug/lifefs-desktop" write-native-manifest "$profile"
  echo "dev Chrome profile with the dev native host: $profile"
  cd apps/desktop
  export LIFEFS_SERVER_URL="http://$listen_addr" LIFEFS_TOKEN_DIR="$dev_dir"
  exec cargo tauri dev --config src-tauri/tauri.dev.conf.json
}

case "${1:-}" in
  config) config ;;
  server) server ;;
  tokens) tokens ;;
  desktop) desktop ;;
  *)
    echo "usage: scripts/dev-stack.sh <config|server|tokens|desktop>, got '${1:-}'" >&2
    exit 2
    ;;
esac
