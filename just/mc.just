# meeting-capture switch-over recipes. See docs/port/cutover.md.

mc_data_dir := env_var("HOME") / "Library/Application Support/com.ujjwalkumar.meetingcapture"

# Stage S0: back up mc's data read only, then count the backup into `<dest>/counts.json`.
[macos]
mc-backup dest="":
    #!/usr/bin/env bash
    set -euo pipefail
    mc="{{ mc_data_dir }}"
    day=$(date -u +%Y-%m-%d)
    dest="{{ dest }}"
    dest="${dest:-$HOME/lifefs-backups/mc-$day}"
    case "$dest" in
      "$mc" | "$mc"/*)
        echo "dest must be outside mc's data folder, got '$dest'" >&2
        exit 2
        ;;
    esac
    if [[ ! -d "$mc" ]]; then
      echo "mc data folder not found: $mc" >&2
      exit 1
    fi
    mkdir -p "$(dirname "$dest")"
    # mkdir without -p fails on an existing dest, so a second run never overwrites a backup.
    if ! mkdir "$dest" 2>/dev/null; then
      echo "dest already exists, refusing to overwrite: $dest" >&2
      exit 1
    fi
    jobs_backup="$dest/mc-jobs-$day.sqlite"
    # The URI form opens the live store read only; a cloned WAL pair could be mid-checkpoint.
    sqlite3 "file:${mc// /%20}/jobs.sqlite?mode=ro" ".backup \"$jobs_backup\""
    # The copy keeps WAL mode, which a read-only open cannot use without its -shm file.
    sqlite3 "$jobs_backup" "PRAGMA journal_mode=DELETE" >/dev/null
    # macOS sqlite3 leaves an empty -shm after the switch; the backup is one file without it.
    rm -f "$jobs_backup-shm"
    echo "jobs backup: $jobs_backup"
    # The native host socket cannot be cloned and is live-only state.
    mkdir "$dest/mc"
    shopt -s dotglob nullglob
    for entry in "$mc"/*; do
      if [[ -S "$entry" ]]; then
        echo "skipped socket: $(basename "$entry")"
        continue
      fi
      cp -c -R -p "$entry" "$dest/mc/"
    done
    if [[ -n "$(find "$dest/mc" -type s -print -quit)" ]]; then
      echo "the clone holds a socket; check $dest/mc" >&2
      exit 1
    fi
    echo "clone: $dest/mc"
    bun "{{ justfile_directory() }}/scripts/mc-counts.ts" "$dest/mc" "$jobs_backup" "$dest/counts.json"
