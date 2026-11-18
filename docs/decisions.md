# Decisions

Status: `accepted` binds the work. `proposed` waits for the owner before any port agent depends on
it. `open` needs a spike or data first.

| # | Decision | Status | Choice |
|---|---|---|---|
| 1 | Server language | accepted | Rust, axum |
| 2 | Source of truth | accepted | Postgres; markdown in `~/knowledge` is a projection |
| 3 | Server host | accepted | The Mac first, Linux VPS later. `afk-agents` for Linux runs |
| 4 | UI stack | accepted | Tauri 2, React 19, TypeScript, Motion |
| 5 | mrec code | accepted | Lift directly; the owner gave permission |
| 6 | Dictation | accepted | Ported after the meeting library phase |
| 7 | Tests | accepted | None until the hardening phase. `just check` is the gate |
| 8 | Meet event durability | accepted | Ack after the desktop SQLite outbox commit. One observation per event, `external_id = <session_id>:<seq>`. No JSONL call logs |
| 9 | Where STT runs | accepted | Desktop for now. The STT job declares where it runs, so a later server runner (fed by an audio upload) needs no pipeline change |
| 10 | Capture helper | open | One 2-hour spike runs mc's Rust helper and mrec's Swift helper on one real call and compares gaps, CPU and `kill -9` recovery. Then pick |
| 11 | Detectors crate | accepted | `crates/detectors`, depends on `telemetry` only |
| 12 | Drive archive and finalize | accepted | Run on the desktop, where the media is |
| 13 | Calendar match input | accepted | Calendar events are observations from `sources/google-calendar`. Matching reads the store, not the network |
| 14 | Secrets | accepted | Encrypted server secrets table for OAuth refresh tokens and API keys. Desktop keeps only its device token in the Keychain |
| 15 | Speaker separation | accepted | `SpeakerSeparation` trait in `stt`. The Nemotron Swift helper builds beside `lifefs-capture` |
| 16 | Finalize failure | accepted | The finalize job goes `Failed` and can be retried. `Call` stays `Finalizing` |
| 17 | Agent tools | accepted | One MCP server on `lifefs-server` for claude-code, codex and pi. mrec's pi extension is retired |
| 18 | Failed jobs and partial output | accepted | A job that cannot finish goes `Failed { kind, pipeline_version }` and keeps its partial output, shown with `status: partial` (a note with transcript only). `kind` is `Transient` (retried on the schedule), `NeedsUser` (retried after the user acts) or `NeedsCodeFix`. When a deploy raises `pipeline_version`, every `NeedsCodeFix` job from an older version is queued again. Any failed job can be retried by hand from the UI or CLI |
| 19 | Retry counters | accepted | Counters live on the job row per wait kind, not inside the state enum |
| 20 | Whisper | accepted | Keep. cargo-deny allows `Unlicense` for `whisper-rs`. Port Whisper beside Parakeet as an extra local model |
| 21 | Telemetry backend | accepted | Local files only until phase 2 ends. Diagnose from bundles and `lifefs debug`. Revisit the backend after phase 2 |
| 22 | First runner | accepted | claude-code runner in phase 1. pi and codex follow |
| 23 | elkjs licence | accepted | `elkjs` (EPL-2.0 OR GPL-3.0-or-later) lays out the docs diagrams. It runs at build time only and ships no code in the site |
