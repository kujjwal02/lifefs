# Porting

lifefs takes its meeting features from two apps and then replaces them.

| App | Where | Stack | Strength |
|---|---|---|---|
| meeting-capture (`mc`) | `~/Documents/personal/meeting-capture`, v0.14.0 | Rust, Tauri 2, JS extension | Captions first: Meet extension, Slack huddle captions, notes pipeline with citations, telemetry |
| mrec | `github.com/akaike-akshay-t/meeting-recording` at `e4a898c` (private; lifted with the owner's permission) | Rust, Tauri 2, React 19, Swift | Audio first: Zoom and Teams detection, local Parakeet, diarisation, voiceprints, library UI, Ask |

## Files

| File | Contents |
|---|---|
| [method.md](method.md) | Two-pass runbook per feature, rules for port agents, parallelism, parity oracle, measured trial times |
| [meeting-capture-spec.md](meeting-capture-spec.md) | `F1` to `F28`: source paths, port mode, target crate, hidden state, size |
| [mrec-spec.md](mrec-spec.md) | `m1.1` to `m9.13`: the same for mrec |
| [cutover.md](cutover.md) | Live state of mc on this Mac, clashes, import, note ownership, stages S0 to S6, risks |

The [roadmap](../roadmap.md) says which feature lands in which phase.

## Hidden state removed in the port

- mc job state derived from six columns, and mrec job state from five plus JSON. lifefs stores one
  `state` column and a transitions table.
- mc `extraction_attempts` counting lock waits too. lifefs counts each wait kind on the job row.
- mc call folder lifecycle spread over about ten JSON and lock files. lifefs uses the `Call` enum.
- mc STT choice in marker files such as `stt/forced`. lifefs stores it in the job row.
- In-memory call status boards and notification de-dup. lifefs derives both from stored state.

## Before writing any Meet code

Read mc's `tools/meet-e2e/driving-meet.md` and `docs/09-meet-extension.md`.
