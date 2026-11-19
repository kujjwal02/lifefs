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
| 14 | Secrets | accepted | Encrypted server secrets table for OAuth refresh tokens and API keys. Desktop keeps only its device token; the token file of decision 52 supersedes the Keychain clause |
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
| 39 | Retry limits | accepted | Network waits give up after 291 tries (the 3-step list, then a day at 5 minutes). A job that runs out of run time is resumed at most 12 times. The 6th lease expiry fails the job as `NeedsCodeFix` |
| 40 | Import size in phase 1 | accepted | Phase 1 imports a sample: `lifefs import mc --recent <n>` brings the n most recent meetings with everything they link to. The schema will change while features are built, so the full import waits for cutover, as a fresh re-import |
| 41 | TranscripTonic | accepted | lifefs does not integrate TranscripTonic. The importer skips its meetings, payloads and job rows. `SourceKind` has no TranscripTonic variant |
| 42 | Imported mc rows | accepted | Rows the mc import writes to `meetings`, `legacy_extractions`, `calendar_matches`, projections and tombstones are frozen. No observation backs them, and a rebuild does not recreate them. The S0 backup is their source |
| 43 | Device token reach | accepted | A device token may write observations for any source, and observations do not record their uploader. Revisit with the device apps |
| 44 | Server transport | accepted | The server binds loopback only. Remote clients use an SSH tunnel until the device apps arrive |
| 45 | mc import writer | accepted | `McImportSink` lives in its own crate, `store-import-mc`, that depends on `store` and `import-mc`. `store` has no mc code. The crate is deleted after cutover |
| 46 | No parallel run | accepted | lifefs never connects to meeting-capture and the two never run at the same time. Phase 2 builds no tool that reads mc data, logs or settings. Test credentials are copied by hand once. Old transcripts are copied by hand later. The cutover follows the proof, once lifefs covers Zoom and Teams in phase 3. S2, S3 and S4 do not exist |
| 47 | Note marker prefix | accepted | Notes keep `%% mc:begin <name> %%` and `%% mc:end <name> %%`, so mc's notes need no conversion (P2-1) |
| 48 | Desktop windows | accepted | Phase 2 is a tray only. The tray popover is the main page, and Settings and the dev inspector open from it. The main window arrives in phase 4 (P2-7) |
| 49 | Phase 2 proof | accepted | One proof week on real calls, with mc used only for Zoom and Teams while lifefs is quit. Done at 5 Meet calls and 3 huddles. The e2e drivers (`just e2e meet`, `just e2e huddle`) test every build before and during the week (P2-8) |
| 50 | Notes folder | accepted | The notes folder is a setting. It defaults to `~/Documents/lifefs/Meetings`, stays there through the proof week and moves to the vault at cutover (P2-9) |
| 51 | Themes | accepted | The tray, windows and extension popup have a light and a dark theme. Appearance in Settings defaults to System and can pin Light or Dark |
| 52 | Device token file | accepted | Device token in an owner-only file until hardening; Keychain later. The desktop app reads `~/.config/lifefs/device.token` and refuses a file readable by group or others or owned by another user, as ssh does. Supersedes the Keychain clause of 14. The hardening phase moves the token back to the OS keychain |
| 53 | Cancel scope | accepted | Cancel is per meeting and holds every job until a person retries. A cancel moves the job and every queued, leased or waiting job of its meeting to `cancelled`, on any revision. New input during the hold is stored and waits. The retry of any cancelled job of the held meeting releases the hold: the chain restarts on the newest input when input arrived during the hold, else every job the cancel stopped runs again |
| 54 | Pause stops content, not the call's life | accepted | Pause on a call source (Meet, `slack-huddle`) stops content: captions, chat, speech and roster names. Lines with no content still reach the server: call start, call end, heartbeats, health, and the user's own Stop and Resume. Lines captured before the pause upload as normal. The native host's pause gate and the huddle reader drop content; the drainer uploads every row. The server keeps a paused call alive on its heartbeats, so a source pause no longer stops the idle clock, and a meeting that ends during a pause ends with its real reason and time. A title that names people is content too: a call that starts or runs while paused carries a neutral title ("Slack huddle" for a huddle) and no channel, window title or workspace, in its start line and in the stored huddle cursor, and the real title is sent when capture records: a huddle sends `titled`, and a Meet tab sends its own `titled` event at every entry to capturing until the app acks one (the worker keeps that fact per session, so a Stop, a reload or an unheard pause end cannot lose it). The native host drops `call_started.title` while Meet is paused, in the one projection that rebuilds a paused body from known fields |
| 55 | A deliberate end is final; only a drop rejoins | accepted | A call that ended in a deliberate leave never rejoins: the next session with the same Meet code or huddle id starts a new call, so back-to-back meetings in one personal Meet room make separate calls and notes. A call that ended in a drop rejoins within twice `calls.idle_timeout_ms`. Deliberate: `left`, `kicked`, `tab_closed`, `window_closed`, `user_stopped`. Drop: `page_unload`, `idle`. Core sorts each reason once (`CallEndReason::end_kind`, an exhaustive match) and the call book reads that. The worker emits `tab_closed` only from the tab's removal, a person closing the tab, so it is deliberate; a crash never removes the tab and ends as `page_unload` through the lost port or `tabs_missing`, and a tab removed while its session is already away ends as `page_unload` too, because its page was lost before the close. Chrome documents no order between the tab port's disconnect (which marks the session away) and `tabs.onRemoved`, so the rule does not rest on one: a removal within `CLOSE_ORDER_WINDOW_MS` (2 s) of the disconnect is the close of a tab that still showed the call and ends `tab_closed`. The tab sends `left` only when its call controls vanish within 5 s after a click on Leave, and ends as `page_unload` when they vanish with no recent click (a lost-connection page, a meeting Meet ended). `window_closed` is deliberate because the huddle reader sends it for a closed window. The desktop going away sends no line, so it ends `idle` |
