# End-to-end drivers on patchrome. They need the test accounts in tools/e2e/README.md.

# Run `meet`, `huddle`, `huddle-spike`, `audio` or `assert <file>`. Extra words go to the driver.
e2e command *args:
    bun tools/e2e/src/main.ts {{ command }} {{ args }}

# The Slack huddle live pass on this Mac: one solo huddle, about 2 min. It takes over Slack, the
# system mic input and Meeting Capture, and gives them back at the end.
# It needs `just dev` up and config/live-slack.local.json (copy config/live-slack.example.json).
live-slack:
    #!/usr/bin/env bash
    set -euo pipefail
    target_dir="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
    cargo build --quiet --locked -p lifefs-ax
    LIFEFS_REPO_ROOT="{{ justfile_directory() }}" LIFEFS_TARGET_DIR="$target_dir" \
      LIFEFS_AX_BIN="$target_dir/debug/lifefs-ax" bun tools/e2e/src/slack-live.ts
