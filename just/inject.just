# Fault injection on this Mac: each LIFEFS_CAPTURE_INJECT case runs through a debug
# lifefs-capture, and the check reads its detector problem, recorder dumps and replay.

# Run the named cases, or all 13. About 40 s each. The terminal needs the Microphone, System
# Audio Recording and Screen Recording grants; the video cases open a Finder window.
[macos]
inject-check *cases:
    #!/usr/bin/env bash
    set -euo pipefail
    target_dir="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
    cargo build --quiet --locked -p lifefs-capture-helper -p lifefs-capture-check -p lifefs-cli
    out="{{ justfile_directory() }}/.scratch/inject-check/$(date -u +%Y%m%dT%H%M%SZ)"
    "$target_dir/debug/capture-check" --helper "$target_dir/debug/lifefs-capture" \
      --lifefs "$target_dir/debug/lifefs" --out "$out" {{ cases }}
