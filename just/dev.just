# Dev loop recipes. See docs/live-testing-and-review.md.

remote_host := "afk-agents"
remote_dir := "lifefs-sync"
dev_log_dir := if os() == "macos" { env_var("HOME") / "Library/Application Support/app.lifefs.dev.desktop/logs" } else { env_var("HOME") / ".local/share/app.lifefs.dev.desktop/logs" }

pc_socket := env_var_or_default("LIFEFS_DEV_DIR", env_var("HOME") / ".config/lifefs-devbuild") / "process-compose.sock"

# Run the dev stack under process-compose: Postgres, the server, the desktop app and the log tail.
# `just dev afk-agents` runs Postgres alone on the VM behind an SSH tunnel.
dev server_on="local":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ server_on }}" in
      local)
        for tool in process-compose jq docker; do
          command -v "$tool" >/dev/null || { echo "just dev needs $tool: brew install f1bonacc1/tap/process-compose jq, and Docker Desktop" >&2; exit 1; }
        done
        mkdir -p "$(dirname "{{ pc_socket }}")"
        exec process-compose up --config process-compose.yaml --use-uds --unix-socket "{{ pc_socket }}"
        ;;
      {{ remote_host }})
        just sync-remote
        ssh {{ remote_host }} "cd {{ remote_dir }} && docker compose up -d --wait postgres"
        echo "Tunnel: 127.0.0.1:54329 -> {{ remote_host }}:54329. Ctrl-C closes it."
        exec ssh -N -L 54329:127.0.0.1:54329 {{ remote_host }}
        ;;
      *)
        echo "server_on must be 'local' or '{{ remote_host }}', got '{{ server_on }}'" >&2
        exit 2
        ;;
    esac

# Stop the local dev stack. Data stays in the compose volume.
dev-stop:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -S "{{ pc_socket }}" ]; then
      # A socket left by a stack that already exited refuses the call; Postgres still stops below.
      process-compose down --use-uds --unix-socket "{{ pc_socket }}" \
        || echo "process-compose answered no down request on {{ pc_socket }}; stopping Postgres" >&2
    fi
    docker compose stop

# Copy the source to the VM. Build outputs and local data stay behind.
sync-remote:
    rsync -az --delete --exclude target/ --exclude node_modules/ --exclude .scratch/ \
      --exclude dist/ --exclude build/ --exclude .react-router/ --exclude .source/ ./ {{ remote_host }}:{{ remote_dir }}/

# Follow dev logs in readable form, times in UTC as the files store them. `service` filters by
# file name prefix.
logs service="":
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    files=("{{ dev_log_dir }}"/{{ service }}*.jsonl)
    if [ ${#files[@]} -eq 0 ]; then
      echo "No logs in {{ dev_log_dir }} for '{{ service }}'" >&2
      exit 1
    fi
    # UTC, not the machine zone: the Mac's zone can differ from the server's, and jq's %z under
    # strflocaltime prints a wrong offset on some jq builds.
    tail -F -n 50 "${files[@]}" | jq -rR --unbuffered '
      fromjson? // {body: .}
      | [ ((.timestamp // "" | sub("\\.[0-9]+"; "") | fromdateiso8601? | strftime("%H:%M:%S UTC")) // "--:--:-- UTC"),
          (.severity_text // "-"),
          (.resource["service.name"] // "-"),
          (.body // ""),
          ((.attributes // {}) | to_entries | map("\(.key)=\(.value)") | join(" ")) ]
      | join("  ")'

# Review a branch: checks, a syntax-aware diff, and files close to their size cap.
review branch base="main":
    just check
    GIT_EXTERNAL_DIFF="difft --color=always" git diff --ext-diff {{ base }}...{{ branch }}
    bun scripts/check-file-size.ts --near

# Install the dev desktop app as ~/Applications/lifefs dev.app and start it.
install-dev:
    #!/usr/bin/env bash
    set -euo pipefail
    # Signing with the trusted "lifefs Dev" certificate keeps the Accessibility grant across
    # rebuilds. LIFEFS_DEV_SIGNING_IDENTITY names another certificate.
    identity="${LIFEFS_DEV_SIGNING_IDENTITY:-}"
    if [ -z "$identity" ]; then
      # -v lists trusted certificates only. An untrusted copy with the same name makes the name
      # ambiguous, and codesign then falls back to an ad hoc signature, so sign by hash.
      identity="$(security find-identity -v -p codesigning | awk '/"lifefs Dev"/ {print $2; exit}')"
    fi
    if [ -z "$identity" ]; then
      echo "No trusted \"lifefs Dev\" code signing certificate. Create one in Keychain Access or set LIFEFS_DEV_SIGNING_IDENTITY." >&2
      exit 1
    fi
    bun install --frozen-lockfile >/dev/null
    target="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
    (cd apps/desktop && APPLE_SIGNING_IDENTITY="$identity" \
      cargo tauri build --debug --bundles app --config src-tauri/tauri.dev.conf.json)
    built="$target/debug/bundle/macos/lifefs dev.app"
    installed="$HOME/Applications/lifefs dev.app"
    codesign --verify --strict "$built"
    osascript -e 'tell application id "app.lifefs.dev.desktop" to quit' 2>/dev/null || true
    # Quit is asynchronous; replacing the bundle under a running app leaves it on the old code.
    for _ in $(seq 20); do pgrep -f "$installed/Contents/MacOS" >/dev/null || break; sleep 0.5; done
    if pgrep -f "$installed/Contents/MacOS" >/dev/null; then
      echo "lifefs dev did not quit within 10 s; quit it and run again." >&2
      exit 1
    fi
    mkdir -p "$HOME/Applications"
    rm -rf "$installed"
    ditto "$built" "$installed"
    open -g "$installed"
    echo "Installed and started $installed"

# Replay failed Meet frames (a debug folder or frames.jsonl) through the extension's reader.
replay-frames target:
    bun tools/replay-frames/replay-frames.ts {{ target }}
