# Dev loop recipes. See docs/live-testing-and-review.md.

remote_host := "afk-agents"
remote_dir := "lifefs-sync"
dev_log_dir := if os() == "macos" { env_var("HOME") / "Library/Application Support/app.lifefs.dev.desktop/logs" } else { env_var("HOME") / ".local/share/app.lifefs.dev.desktop/logs" }

# Start the dev stack. `just dev afk-agents` runs Postgres on the VM behind an SSH tunnel.
dev server_on="local":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ server_on }}" in
      local)
        docker compose up -d --wait postgres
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
    echo "Postgres: postgres://lifefs@127.0.0.1:54329/lifefs"

# Stop the local dev stack. Data stays in the compose volume.
dev-stop:
    docker compose stop

# Copy the source to the VM. Build outputs and local data stay behind.
sync-remote:
    rsync -az --delete --exclude target/ --exclude node_modules/ --exclude .scratch/ \
      --exclude dist/ --exclude build/ --exclude .react-router/ --exclude .source/ ./ {{ remote_host }}:{{ remote_dir }}/

# Follow dev logs in readable form, times in IST. `service` filters by file name prefix.
logs service="":
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    files=("{{ dev_log_dir }}"/{{ service }}*.jsonl)
    if [ ${#files[@]} -eq 0 ]; then
      echo "No logs in {{ dev_log_dir }} for '{{ service }}'" >&2
      exit 1
    fi
    tail -F -n 50 "${files[@]}" | TZ=Asia/Kolkata jq -rR --unbuffered '
      fromjson? // {body: .}
      | [ ((.timestamp // "" | sub("\\.[0-9]+"; "") | fromdateiso8601? | strflocaltime("%H:%M:%S IST")) // "--:--:-- IST"),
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
