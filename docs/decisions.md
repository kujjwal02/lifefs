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
| 24 | Job row granularity | accepted | One job row per (meeting, step), as in mrec. A meeting whose note was written but whose extraction failed has a `Succeeded` render job and a `Failed` extraction job |
| 25 | Lease timing | accepted | 2 min lease, renewed every 30 s, 15 min maximum run, as in mc. A claude-code extraction runs for minutes |
| 26 | Imported failed extractions | accepted | mc's failed extraction rows import as `Failed { kind: Transient, pipeline_version: "mc-0.14.0" }`. `lifefs retry --failed` picks them up. The `Job` enum has no `NeedsExtraction` state |
| 27 | Import baseline | accepted | S0 counts the frozen clone and stores the counts file beside the backup. The phase 1 done-when compares the import against that file, not against the counts in `port/cutover.md` |
| 28 | Secrets key | accepted | The secrets table key is a file with mode 0600. The server config holds its path. The Mac and a VPS use the same mechanism |
| 29 | Token scopes | accepted | `Device` (upload observations), `Admin` (CLI), `AgentRead`, `AgentControl` |
| 30 | Phase 1 scope | accepted | `lifefs debug replay` moves to phase 3 with the detectors. `lifefs reprocess` moves to phase 2 with pipeline orchestration. The importer stores raw Meet and huddle lines; their parsers stay in phase 2 |
| 31 | Search in phase 1 | accepted | `lifefs search` and `GET /search` over imported observations ship in phase 1 |
| 32 | Store timestamps | accepted | Domain types keep jiff 0.2, because schemars supports only jiff 0.2. The store converts to `time::OffsetDateTime` at the SQL edge |
| 33 | Job step order | accepted | The store leases any due job and does not know the pipeline order. Phase 2 orchestration enqueues the next step after a success |
| 34 | Job worker | accepted | The server worker keeps one handler per `JobKind` and leases only kinds that have a handler. Phase 1 registers none, so imported jobs stay as imported |
| 35 | Token scopes rule | accepted | A token holds a set of scopes. A route accepts any one match. `Admin` passes every route; `AgentControl` includes `AgentRead`. `/health` needs a token |
| 36 | Import source | accepted | `lifefs import mc` reads only an S0 backup. A read-only reader of the live mc database still writes its `-shm` file |
| 37 | Login environment | accepted | When the captured login environment has no `USER`, the runner fills it from `id -un`. claude-code needs `USER` to read its Keychain sign-in |
| 38 | Free text in logs | accepted | Panic and error messages go to per-service files in `<log dir>/text/`, never to the daily log. Code logs `error.kind` codes |
| 39 | Retry limits | proposed | Network waits give up after 291 tries (the 3-step list, then a day at 5 minutes). A job that runs out of run time is resumed at most 12 times. The 6th lease expiry fails the job as `NeedsCodeFix` |
| 40 | Import size in phase 1 | accepted | Phase 1 imports a sample: `lifefs import mc --recent <n>` brings the n most recent meetings with everything they link to. The schema will change while features are built, so the full import waits for cutover, as a fresh re-import |
| 41 | TranscripTonic | accepted | lifefs does not integrate TranscripTonic. The importer skips its meetings, payloads and job rows. `SourceKind` has no TranscripTonic variant |
| 42 | Imported mc rows | accepted | Rows the mc import writes to `meetings`, `legacy_extractions`, `calendar_matches`, projections and tombstones are frozen. No observation backs them, and a rebuild does not recreate them. The S0 backup is their source |
| 43 | Device token reach | accepted | A device token may write observations for any source, and observations do not record their uploader. Revisit with the device apps |
| 44 | Server transport | accepted | The server binds loopback only. Remote clients use an SSH tunnel until the device apps arrive |
| 45 | mc import writer | accepted | `McImportSink` lives in its own crate, `store-import-mc`, that depends on `store` and `import-mc`. `store` has no mc code. The crate is deleted after cutover |
