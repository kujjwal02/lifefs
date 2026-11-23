# meeting-capture port specification

Test notes below are input for the hardening phase. The port writes no tests.

Source: `~/Documents/personal/meeting-capture` at v0.14.0 (commit `9ea7e3a`). Paths below are
repo-relative (GitHub style). Feature status and traps come from its `docs/03-roadmap.md`,
`docs/05-checklist.md` and `tools/meet-e2e/driving-meet.md`.

## Facts that apply to every feature

- The repo has zero automated tests (no `#[test]`, no `tests/`, no JS tests). Proof was real calls,
  `just meet-e2e`, `just inject-check`, synthetic call folders, and subagent reviews. Every "test to
  bring along" below is a test to write during the port.
- lifefs caps `*.rs` at 400 lines and functions at 60. 52 source files exceed 400 lines. "Lift as
  is" still means splitting those files by domain job. Files over cap are listed per feature.
- Client recordings and logs never go into a repo. Real call folders exist only under
  `meeting-capture/.scratch/2026-11-11-stt-deepgram/home/data/` (browser-call log, huddle logs,
  `calls/<id>/` with `audio.json`, `finalize.json`, `stt/`). Use them to shape synthetic fixtures.
- Size estimate: lift ~1200 lines per evening, adapt ~600, rewrite ~300, plus test time.
- Port modes: lift = copy with renames (`mc` to `lifefs`, `meetingcapture://` to `lifefs://`) and
  file splits; adapt = named changes; rewrite = new code from the spec, old code as reference.

## Open decisions to settle before dispatch

| # | Decision | Recommendation |
|---|---|---|
| D1 | Durability point for Meet events. Today: fsync to `browser-calls/*.jsonl`, then ack | Ack after the desktop SQLite outbox commit. One observation per event, `external_id = <session_id>:<seq>`. Drop the JSONL logs |
| D2 | Where STT runs. Stems stay on the device, Deepgram needs samples | Desktop runs the STT job and uploads per-window transcripts as observations. Server never sees WAVs |
| D3 | Capture helper: meeting-capture Rust vs mrec Swift | Decision 10 in `docs/decisions.md`. This spec assumes the Rust helper |
| D4 | Detectors have no crate in `docs/architecture.md` | Add `crates/detectors` (depends on `telemetry` only) and one LikeC4 element |
| D5 | Drive archive needs local files | Runs in desktop, not server |
| D6 | Calendar match: live `events.list` per meeting vs stored events | Store events as observations from `sources/google-calendar`; match reads the store. Removes the network call from the pipeline step |
| D7 | Secrets: today in `settings.toml` (owner-only) | Server secret table for OAuth refresh tokens and API keys; desktop keeps only its device token, in an owner-only file until hardening (decision 52) |

## Feature specs

### F1. Telemetry: OTel-shaped JSON lines, flight recorder, trace ids, debug mode

1. `crates/telemetry/src/`: `init.rs` (`TelemetryConfig`:82, `init`:133, `dump_recorder`:192,
   `LogSink`:74, `FileLevel`:93), `line.rs`, `parsed.rs` (`Entry`:31, `Severity`:112),
   `recorder.rs` (10 min / 8 MB ring, `DumpReason`:30), `trace.rs` (`TraceId::for_call`:21,
   `for_pipeline_run`:28), `debug_mode.rs` (`DebugMode`:20), `log_file.rs` (daily, 14 days, 1 GB),
   `resource.rs` (`Service`:10), `tap.rs` (`LineTap`:14), `env.rs`, `metrics.rs`.
2. Adapt. Rename services (`app` to `desktop`, add `server`). Keep line shape and trace id rule.
   Split `line.rs` (474), `metrics.rs` (648), `parsed.rs` (440).
3. `crates/telemetry`.
4. None. Everything else logs through it.
5. Debug mode `enabled_until` lives in `settings.toml` and is polled every 30 s
   (`crates/app/src/debug_mode.rs`), then pushed to helpers and extension. Store it as one row with
   an expiry; push on change.
6. 3,107 lines. 3 evenings.
7. Proven by phase 3d checks: trace ids, recorder dumps on injected faults. Bring: golden-line test
   (span to JSON line), recorder ring eviction by size and age, trace id stability for one
   `call.id`.

### F2. Detectors, verdict, replay, debug report bundles

1. `crates/detectors/src/`: `Detector` trait (`lib.rs`:38), `DetectorKind`:53, `problem.rs`
   (`Layer`:5, `Problem`:92), `host.rs` (853, host clock steps on line time), `captions.rs`,
   `capture.rs` (485), `verdict.rs` (`verdict`:39). CLI: `crates/cli/src/debug/` (`replay.rs`,
   `timeline.rs`, `bundle.rs`, `otlp.rs`). Report writer: `crates/app/src/call_debug.rs` (1,533)
   and `call_debug/redaction.rs`.
2. Detectors lift. Report bundles adapt: reports read jobs and calls from Postgres, not
   `jobs.sqlite`. Split `host.rs`, `capture.rs`, `call_debug.rs`, the four CLI debug files.
3. `crates/detectors` (D4); report writer in `crates/desktop`; replay in `crates/cli`.
4. F1. Capture detectors need F18 line names.
5. Notification de-dup "once per reason per outage" is in memory (`call_status.rs` `Board`:224).
   Derive from stored problem start and end rows.
6. 2,420 + 1,840 CLI + 1,900 report = 6,160 lines. 6 evenings.
7. Proven by `just inject-check` (each fault raises its problem) and `mc debug replay` on bundles.
   Live detector board check is open. Bring: replay over a saved synthetic bundle, assert firings
   and verdict layer; redaction test on a report.

### F3. Job store, lease, retry schedules

1. `crates/jobs/src/`: `schema.rs` (5 migrations, table `meetings`), `lib.rs` (`Step`:55,
   `InputKind`:88, `StoreError`:243), `state.rs` (`JobState`:11 derived by `state()`:191,
   `FailureKind`:144, `inferred`:180), `lease.rs` (2 min lease, renew 30 s, 15 min max run,
   `RunOutcome`:32, `StepRetry`:53, `NetworkFault`:73), `retry_schedule.rs` (extraction 5 min /
   30 min / 2 h; network 5 min / 30 min / 2 h then doubling to 24 h).
2. Rewrite. lifefs `Job` enum `Queued, Leased, WaitingRetry, Succeeded, Failed, Cancelled` with a
   pure `step`, Postgres `jobs.state` plus `job_transitions`. Keep the lease and input-revision
   semantics and the retry delay tables as data.
3. `crates/core` (enum, step, schedules), `crates/store` (tables, lease SQL).
4. F1.
5. Job state is derived from `finished_step`, `failure`, `failure_kind` (migration-4 backfill),
   `extraction_attempts`, `next_extraction_at_ms`, `retry_count`, `run_token`,
   `run_renewed_at_ms`. `extraction_attempts` also counts `audio.lock` waits
   (`crates/pipeline/src/transcribe/mod.rs`:65, 12 tries). Store one `state` column, a separate
   counter per wait kind, and the meeting step as its own column.
6. 2,025 lines. Rewrite 4 evenings.
7. Proven by phase 1 step 2 checks and a reviewer pass; no test. Bring: `step` table tests for
   every state and event, a killed run resumed under a new lease (roadmap phase 1 done-when), a
   newer input revision that supersedes a running lease.

### F4. Common transcript format and log parsers

1. `crates/sources/src/`: `lib.rs` (`Transcript`:14, `Source`:66, `Platform`:78,
   `SpeakerNaming`:88, `Segment`:99, `ChatMessage`:107), `browser_call.rs` (`CallEvent`:26,
   `LogLine`:16, `summarize`:213, `caption_refusal`:257, `parse`:400, `EndReason`:340),
   `slack_huddle.rs` (`LogLine`:18, `parse`:184, `is_dm`:460), `append_log.rs` (`AppendLog`:73,
   flush per line, fsync by interval and on last).
   `transcriptonic.rs` is out of scope and not ported (decision 41).
2. Adapt. `Transcript` moves to core. Parsers read observation bodies instead of files.
3. `Transcript` in `crates/core`; Meet parser in `crates/sources/meet`; huddle parser in
   `crates/sources/slack-huddle`; `AppendLog` only if D1 keeps JSONL.
4. F3 for ids; nothing else.
5. None in code. Parse errors name the field via `serde_path_to_error`; keep that.
6. 1,737 lines. 2 evenings. Split `browser_call.rs` (613), `slack_huddle.rs` (495).
7. Proven by real logs through `mc reprocess`. Bring: parse fixtures, one synthetic Meet log
   (captions, chat, roster, rejoin, `call_ended`) and one huddle log (rows, overlay while hidden,
   backlog), each to a golden `Transcript`.

### F5. Settings, app dirs, settings side effects

1. `crates/pipeline/src/settings/`: `file.rs` (`ProviderKind`:127, `Effort`:168), `edit.rs`
   (`edit`:95), `validate.rs`, `app_dirs.rs` (`MEETING_CAPTURE_HOME` override).
2. Rewrite. Server config and source connections in Postgres; desktop-local settings (capture,
   Meet, Slack reader) in desktop SQLite. Keep "errors name the field" validation.
3. `crates/store`, `crates/server` (routes), `crates/desktop`.
4. F3; D7.
5. Changing LLM provider or base URL without a new key deletes the stored key; saving a provider
   queues every transcript-only note (`Pipeline::queue_missing_extractions`, `lib.rs`:188). Make
   both explicit commands, not save side effects.
6. 1,344 lines. 3 evenings (rewrite of the shape, not the UI).
7. Proven by hand through the settings window. Bring: validation table test per field.

### F6. CLI

1. `crates/cli/src/main.rs` (`ingest`, `reprocess [--discard-edits]`, `merge`, `retry`,
   `transcribe`, `extract [--provider --model --reply --print-prompt]`, `sweep`, `list`),
   `archive.rs`, `drive.rs`, `debug/*`.
2. Adapt. Calls go to the server API or `store` directly. Times shown in IST.
3. `crates/cli`.
4. F3, F15; debug subcommands need F2; archive needs F25.
5. `mc transcribe` writes the `stt/forced` marker; see F16.
6. 2,611 lines. 3 evenings, spread over the features that own each subcommand.
7. Proven by daily use. Bring: `lifefs list` snapshot test over a seeded store.

### F7. Meet extension: captions, chat, roster, acked queue, popup

1. `extension/`: `page-hook.js` (531, hooks `RTCPeerConnection`, opens own `captions` and
   `captions_v2` channels), `page/wire.js` (667, protobuf decode), `content/main.js` (656),
   `content/caption-source.js` (pure; 20 s caption wait, 45 s press answer, 3 presses, 2 channel
   reopens), `content/dom-readers.js` + `selectors.js` (MIT `0cb5eb5`, with their licence file
   `LICENSE-transcriptonic` kept for attribution; the project itself is out of scope, decision 41),
   `background.js` (660, worker, native port, queue), `session-rules.js`
   (pure: `decide`:52, `restoreState`:36, `RESUME_WINDOW_MS` 5 min, `STATE_KEYS`:31),
   `call-events.js`, `telemetry-rows.js`, `popup/`, `manifest.json`, `PROTOCOL-NOTES.md`.
2. Adapt. JS to TypeScript with strict types; popup to React. Keep `session-rules` and
   `caption-source` pure (no `chrome.*`, no clock). Split every file over 300 lines.
3. `apps/extension`.
4. F8 (transport), F9 (receiver).
5. `sessionStorage` session ids; `chrome.storage.local` queue and `nextSeq` (seeded from install
   time in microseconds); `chrome.storage.session` `reloaded_for`, `debugModeUntil`, last
   `call_status`. Model the session lifecycle as one TS union with `decide` as its step.
6. 3,800 lines (without tab video). 7 evenings.
7. Proven by 3 real Meet calls (second tab, browser restart, app quit mid-call) and `just meet-e2e`.
   Bring: `decide` table tests in Bun, caption-source press/refusal tests, `wire.js` decode
   fixtures from synthetic frames. Read `docs/09-meet-extension.md` and
   `tools/meet-e2e/driving-meet.md` first. Known gap: DOM reader gives one line per 1,200-char
   monologue.

### F8. Native messaging host

1. `crates/native-host/src/`: `lib.rs` (`is_host_mode`:33, `run`:41), `frames.rs` (8 MiB in,
   1 MiB out, `FrameFlow`:9), `socket.rs` (Unix socket, named pipe), `manifest.rs` (`register`
   per browser). Host mode entry in `crates/app/src/main.rs`. Adapted from Anarlog
   `chrome-native-host` (MIT, `6fd155a`).
2. Lift. Keep the MIT notice. Socket name changes.
3. `crates/desktop` (host mode runs before Tauri starts, so Chrome can start the app).
4. F1.
5. None. The dev app overwrites the installed host manifest; keep the trap note.
6. 596 lines. 1 evening.
7. Proven by every real Meet call. Bring: frame round-trip test with length limits.

### F9. Browser call intake: call book, rejoin, idle end, ack

1. `crates/app/src/browser_calls.rs` (1,785: `BrowserCalls`:60, `ExtensionMessage`:492,
   `AppMessage`:689, `Port`:942), `browser_calls/call_book.rs` (`CallBook`:27, `take_event`:252,
   `end_idle_calls`:347, `open_session`:401, `rejoined_log`:454, `IDLE_CALL_END` 5 min,
   `REJOIN_WINDOW` 10 min), `log_folder.rs` (`.rejoin` index), `call_log.rs`.
2. Rewrite. Split port handling (desktop) from call bookkeeping (core `Call` transitions). Ack
   after the durable write (D1).
3. Port and ack in `crates/desktop`; Meet event types in `crates/sources/meet`; transitions in
   `crates/core`.
4. F7, F8, F10, D1.
5. `<session_id>.rejoin` files; `MeetChangeLines` (`is_extension_connected`, per-call `health`,
   `is_port_held`, `is_pages_away`); `tab_video` map; `call_status_sent_at`. Store session to
   call linkage as a column; keep the change-line de-dup as derived state.
6. 2,768 lines. Rewrite 6 evenings.
7. Proven: start and end within 5 s, rejoin within 10 min gives `call.resumed` with the same id.
   Bring: call book tests for resend, late events, rejoin in and out of window, idle end.

### F10. Call stream, status board, notifications

1. `crates/app/src/calls.rs` (`CallEvent`:22, `CallEndReason`:55), `call_status.rs` (1,223:
   `CallState`:46, `Observation`:76, `Board`:224, `TrackedCall`:238, 1 s tick),
   `finished_logs.rs` (`app_restarted` at launch).
2. Rewrite into the lifefs `Call` lifecycle (`Detected, Recording, Paused, Ended, ...`). The tray
   view is a projection over stored state.
3. `crates/core` (enum, step), `crates/desktop` (tick, notifications), `apps/desktop-ui`.
4. F9, F11; F19 for recording states.
5. Board (waiting, recording, problem, stopped, ended) is in memory and rebuilt from logs at
   restart; "Stop recording this call" lives as log lines replayed at reopen. Store `Paused` and
   problems as transitions.
6. 1,642 lines. Rewrite 4 evenings.
7. Proven on real calls including an app kill mid-call. Bring: step tests; restart test that
   keeps open calls open (lifefs drops mc's `app_restarted` end; idle or Stop ends them).

### F11. Slack huddle captions

1. `crates/huddle-captions/src/`: `lib.rs` (`spawn`:106, `WatchSettings`:30, `Notice`:60),
   `mac/watcher.rs` (0.5 s poll, captions tab press timers), `mac/ax.rs`, `mac/tree.rs`,
   `mac/huddle.rs`, `profile.rs` (`LayoutProfile`:14, `load`:117, `probe_order`:155),
   `tracker/` (captions, panel, health), `log.rs` (schema 1). App wiring:
   `crates/app/src/huddles.rs`.
2. Lift the AX reader and profiles. Adapt the writer: lines go to the outbox instead of
   `huddles/*.jsonl`.
3. `crates/sources/slack-huddle`; wiring in `crates/desktop`.
4. F4, F10; outbox from roadmap phase 2.
5. Tab press timers (start, retry at 10 s, after 2 min hidden) are in memory. A huddle log is not
   resumed across app restart; huddle logs are never purged. Make the huddle a `Call` with a stored
   source state so restart resumes it.
6. 2,345 + 240 lines. 3 evenings.
7. Proven by 2 solo huddles on Slack 4.52.171. Multi-person, 45-minute and Thread-tab checks are
   open. Bring: tracker tests over recorded AX tree snapshots (synthetic text), profile load and
   override-folder test.

### F12. Google OAuth and calendar match

1. `crates/pipeline/src/google.rs` (690: `OAuthClient`:76, `sign_in`:253 PKCE plus loopback,
   `access_token`:515, `overlapping_events`:639), `calendar.rs` (`CalendarMatch`:13, rank:354:
   Meet code, then overlap, then Meet link, then first account; huddles never match).
2. Adapt. OAuth moves to the server; calendar events become observations (D6); rank stays a pure
   function.
3. `crates/sources/google-calendar`; rank in `crates/pipelines/meetings`.
4. F3, F5, D7.
5. Account "needs sign-in" flag in memory (`GoogleAccounts`, `calendar.rs`:95). Store it as the
   source connection state `NeedsAuth`. Consent screen must be "In production", else tokens die
   in 7 days.
6. 1,077 lines. 3 evenings.
7. Proven on one account. Two-account real match and 8-day token life are open. Bring: rank tests
   over synthetic events for each tiebreak.

### F13. LLM extraction with citations, quote check, repair turns

1. `crates/pipeline/src/extraction/`: `mod.rs` (`MeetingNotes`:21, `Citation`:130,
   `reply_schema`:146 via schemars), `prompt.rs` (`Prompt`:11, `render`:130), `reply.rs`
   (`judge`:49, `check_quotes`:60, `Verdict`:23, 2 repair turns), `citations.rs`
   (`CitationVerdict`:27: exact, neighbour, fuzzy, moved, failed). Providers:
   `crates/pipeline/src/llm/` (`claude_code.rs` 479: `claude -p --output-format stream-json
   --json-schema`, no tools, fixed `claude` search paths; `api.rs` rig `prompt_typed`).
2. Adapt. Providers become `AgentRunner` implementations; prompt, schema, judge and quote check
   stay. Keep rig's `prompt_typed`, never `Extractor`. Watch the finish reason for truncation.
3. Runners in `crates/agents`; prompt and checks in `crates/pipelines/meetings`.
4. F3, F4.
5. `extraction_json`, `extraction_provider`, `extraction_error` columns; `claude-code/` work
   folder. Store the prompt version with each extraction.
6. 1,041 + 961 lines. 4 evenings.
7. Quote check matched the Python prototype on 26 recorded replies (not in the repo; reviews in
   `meeting-capture/.scratch/2026-10-17-deepening/5-reply-verdict/`). Bring: verdict table tests
   per class, one recorded synthetic reply per repair path, schema snapshot test.

### F14. Note render and edit-safe vault write

1. `crates/pipeline/src/render/mod.rs` (808: `note`:184, minijinja `note.md.j2`, overridable;
   block ids `^sN`; escaping), `vault/mod.rs` (`section_write`:145, `has_user_edits`:186),
   `vault/splice.rs` (`%% mc:begin/end %%` markers, frontmatter merge), `vault/durable_write.rs`
   (stage in `note-staging/`, rename, fsync dir), `vault/note_path.rs`
   (`YYYY/MM/yyyy-mm-dd-hhmm-<slug>.md`, id suffix on clash).
2. Adapt. Keep the `mc` marker prefix (`%% mc:begin %%`), so notes need no conversion. Note path
   and hashes move to a projection table.
3. `crates/projector`.
4. F13 output, F12 match, F4.
5. `note_path`, `note_sha256`, `note_section_sha256s`, `pending_note_sha256s` columns. lifefs
   keeps none of them: the import reads `note_path` once for the transcript (decision 102).
6. 1,624 lines. 3 evenings. Split `render/mod.rs`.
7. Proven by phase 1 checks and real notes. Bring: golden render, escape test (no headings, links
   or markers from transcript text), splice keeps a user edit, "overwrite my edits" path, clash
   suffix.

### F15. Pipeline orchestration: intake, steps, sweep, merge, reprocess

1. `crates/pipeline/src/lib.rs` (706: `Pipeline`:138, `run`:231, `run_steps`:390,
   `match_step`:497, `extract_step`:535, `reprocess`:264, `refresh_recordings`:281),
   `intake.rs` (`take_in_unless_short`:100: under 3 caption lines or 120 s huddle gives no note
   unless STT can run; `merge`:143), `sweep.rs` (at launch and every 5 min, 2 threads).
2. Rewrite. Each step is a job kind on the lifefs job runner. Intake becomes "observations for a
   call arrived".
3. `crates/pipelines/meetings`; scheduling in `crates/server`.
4. F3, F4, F12, F13, F14; F16 later.
5. `input_revision`, `input_path`, `input_kind` tie a row to a file. In lifefs the input is a set
   of observation ids plus a revision.
6. 1,109 lines. Rewrite 4 evenings.
7. Proven: re-post updates the row and rewrites the note; `mc merge` joined two meetings.
   Bring: fixture call through all steps with a fake runner; rerun is a no-op.

### F16. Speech-to-text fallback per 5-minute window

1. `crates/stt/src/`: `lib.rs` (`SpeechToText`:248, `ProviderKind`:22, `FailureClass`:176),
   `deepgram.rs` (nova-3, `diarize_model=v2` on remote stem), `ogg_opus.rs` (24 kbps, silences
   over 1 s cut, `encode`:147). Orchestration in `crates/pipeline/src/transcribe/`: `mod.rs`
   (1,330: `transcribe`:518, `send_windows`:712, `wait_for_audio`:1031), `checks.rs` (empty, too
   few, failed, sparse, other script), `windows.rs` (`decide`:98), `coherence.rs` (LLM garbled
   check), `timeline.rs` (`speaker_names`:262 by time overlap, `drop_echo`:335 at 0.4 s),
   `audio.rs`, `requests.rs` (replies keyed by options plus SHA-256 of samples).
2. `stt` lift. `transcribe/` adapt: decision state moves to the job row; runs on the desktop (D2).
3. `crates/stt`; orchestration in `crates/pipelines/meetings` run by the desktop job host.
4. F15, F18 (stems), F13 runner for the coherence check.
5. `stt/choice.json`, `stt/forced` (deleting it changes behaviour), `stt/coherence.json`,
   `wNNN-*.json`, `clips-*.json`. A stem change silently sends the meeting to step 1
   (`saved_replies_match_stems`:1221). Store choice, forced flag and verdict in the job; keep reply
   cache files keyed by hash.
6. 2,026 (minus 1,004 Wispr) + 2,998 lines. 6 evenings.
7. Proven: captions-off call, Hinglish call, good-captions call with no extra request, rerun with
   no request, killed upload resumed. Bring: window `decide` tests, speaker naming and echo drop
   over synthetic word lists, Opus encode round trip, cache-key test.

### F17. Wispr Flow provider

1. `crates/stt/src/wispr/` (1,004 lines, `wispr` feature).
2. Do not port. It borrows a desktop session token and breaks Wispr's ToS.

### F18. Two-stem audio capture helper

1. `crates/capture/src/` (`call.rs` `CallAudioSource`:24, `mic.rs` `MicRule`:14 Bluetooth rule
   and `mic_pick`:220, `mac/tap.rs` 676 global mono tap in a private aggregate, `mac/hal.rs`
   listeners, `mac/sleep.rs` holds sleep up to 20 s, `mac/permission.rs`, `ring.rs` SPSC);
   `crates/stem-timing/src/lib.rs` (`Stem`:14, `MicPickReason`:152); `crates/stem-writer/src/`
   (`Segment::start`:174, 16 kHz WAV, host-time placement, PI drift ≤1000 ppm, fsync 4.5 s,
   `next_segment_number`:638, `repair_folder`:50); `crates/capture-protocol/src/lib.rs`
   (`AudioCommand`:41, `AudioReport`:68); helper `crates/mc-capture/src/` (`audio.rs`,
   `devices.rs`, `probe.rs`, `record.rs` 1,571, `main.rs`). Supervisor:
   `crates/app/src/call_capture.rs` (2,845: `AudioState`:119, `Supervisor`:1134,
   `ProcessPhase`:1520, hang 15 s, stop 12 s) and `call_capture/restart_backoff.rs` (1/2/4 s,
   then 30 s and 5 min).
2. Capture, stem-timing, stem-writer, protocol: lift (D3). Helper binary: adapt names and the
   data folder. Supervisor: rewrite as a `CaptureProcess` enum with a pure step; it feeds the
   `Call` enum.
3. `crates/capture` (`lifefs-capture` bin); supervisor in `crates/desktop`.
4. F1, F10; mic-holder detection from mrec for non-Meet calls.
5. Segment number from the max over `audio.json`, `video.json` and `NNN-` files plus 1;
   `audio.json` segment states; `audio.lock`; `states`, `video_states`, `permissions` maps in
   `CallCapture`. Store segment number and state per segment in the desktop DB; keep OS locks.
6. 2,460 + 264 + 2,848 + 918 + 3,334 + 2,913 = 12,737 lines. 14 evenings (8 lift, 6 rewrite).
7. Proven: `kill -9` of app and helper leaves playable stems; meet-e2e records with no click.
   Open: AirPods mid-call, sleep mid-call, CPU under 5%. Bring: stem-writer placement, gap and
   drift tests on synthetic buffers; repair of a killed WAV header; supervisor step tests.

### F19. Fault injection

1. `crates/capture-check/src/` (`driver.rs` 448), `crates/mc-capture/src/inject.rs`
   (`MC_CAPTURE_INJECT` timetable, debug builds).
2. Lift. Env var to `LIFEFS_CAPTURE_INJECT`.
3. `crates/capture` (dev bin), recipe `just inject-check`.
4. F18, F2.
5. None.
6. 1,509 lines. 2 evenings.
7. It is the proof for F2 and F18 capture detectors. Run it in CI on the Mac runner.

### F20. Huddle window video

1. `crates/video-capture/src/` (`mac/stream.rs` ScreenCaptureKit by window id, `mac/encoder.rs`
   HEVC 1280x720 15 fps, `mac/muxer.rs`, `writer.rs` `VideoSegmentWriter`:76, `playlist.rs` 2 s
   HLS, `manifest.rs` `VideoSegmentState`:29, `repair.rs`), helper `crates/mc-capture/src/video.rs`
   (1,630), `request-screen-recording` subcommand.
2. Lift.
3. `crates/capture`.
4. F18, F11 (window id).
5. `video.json`, `video.lock`. Same treatment as F18.
6. 3,174 + 1,630 lines. 5 evenings.
7. Proven: 60 s covered-window test and `kill -9` repair. No real huddle. Bring: playlist repair
   test, manifest round trip.

### F21. Meet tab video and shortcut press

1. Extension `tab-video.js` (616), `offscreen/capture.js` (455 WebCodecs HEVC else H.264),
   `offscreen/fmp4.js`; `crates/video-capture/src/tab_video.rs` (`TabVideoWriter`:138);
   `crates/app/src/call_capture/tab_video.rs` (438); shortcut press
   `crates/browser-shortcut/src/lib.rs` (`Shortcut::from_chrome`:113, `press`:287 via
   `CGEventPostToPid`) and `crates/app/src/call_capture/meet_shortcut.rs` (1 press per 3 s, 3 per
   refusal); `tools/replay-frames.mjs`.
2. Adapt (TS in extension; Rust lifts).
3. `apps/extension`, `crates/capture`, `crates/desktop`.
4. F7, F8, F9, F20, F22.
5. Tab clock offset kept from the first part until audio reports sleep or a new segment;
   per-call press counters in memory. Store the offset per segment; make press policy a pure
   step with stored counters.
6. 1,269 JS + 381 + 438 + 527 + 491 lines. 5 evenings.
7. Proven by one meet-e2e run with a canvas source. Real call, `MEET_TAB_CALIBRATION_MS` (60) and
   non-US layout are open. Bring: shortcut parse tests, fMP4 fragment replay over synthetic frames.

### F22. Finalize `call.mp4`

1. `crates/call-finalize/src/`: `lib.rs` (`finalize_folder`:102), `plan.rs` (665: `plan_folder`:125,
   `CallTimeline`:110), `mix.rs` (soft limiter), `mac/mp4.rs` (738 AVFoundation, 16 kHz AAC
   48 kbps), `mac/transcode.rs`; protocol `crates/capture-protocol/src/finalize.rs`.
2. Lift.
3. `crates/capture`.
4. F18, F20, F21.
5. `finalize.json` (outcome, manifest sizes and mtimes), `.call.partial.mp4`, `finalize.lock`.
   These become the `Finalizing` and `Finalized` states of `Call`.
6. 1,700 lines. 3 evenings.
7. Proven on synthetic folders only. Bring: `plan` tests over synthetic manifests (gaps,
   mismatched parts, letterbox).

### F23. Media retention: fragment cleanup and 90-day purge

1. `crates/call-finalize/src/purge.rs` (996: `purge_expired_media`:153,
   `delete_finalized_fragments`:252, `MAX_CLOCK_STEP` 48 h), `record.rs`;
   `crates/call-folder/src/lib.rs` (`FolderLock`:27, `call_folders`:88).
2. Rewrite eligibility as `Call` transitions `Finalized` to `Purged`; lift lock helpers.
3. `crates/core` (rule), `crates/desktop` (runner), `crates/capture` (deletion).
4. F22, F10.
5. Purge clock in `calls/media-purge-run.json` advances at most 48 h per run and lags forever
   after a gap; `media-first-seen.json`, `media-purge.json` per folder; `open-calls.json` keep
   list. Use wall clock plus `Ended` timestamp from the store; drop the private clock.
6. 1,977 lines. Rewrite 3 evenings.
7. Synthetic folders only. Bring: eligibility table tests (open call kept, archived skipped,
   cleanup only after good finalize plus 1 h).

### F24. Drive archive and restore

1. `crates/pipeline/src/archive/` (`mod.rs` 1,601: `ArchiveReadiness`:229, `ArchiveOutcome`:237;
   `flac.rs`; `open_calls.rs`), `drive.rs` (1,113, MD5 verify),
   `crates/call-folder/src/drive_record.rs` (`ArchiveState`:74 `uploading`, `uploaded`,
   `media_deleted`), `crates/call-finalize/src/archive.rs`, `crates/app/src/drive_archive.rs`
   (hourly sweep), `crates/cli/src/archive.rs`, `drive.rs`.
2. Adapt. Runs on the desktop (D5); `drive.json` state becomes `Call::Archived`.
3. `crates/desktop`; Drive client could later sit in a `sources/google-drive` crate.
4. F12 OAuth, F22, F23, F14 (note links rewritten).
5. `drive.json`, `archive.lock`, `SweepGuard` atomic in memory.
6. 3,800 lines. 6 evenings.
7. FLAC round trip on synthetic stems only; no real Drive upload. Bring: FLAC round trip, state
   step tests, resume after kill mid-upload with a fake Drive.

### F25. Media deep links

1. `crates/call-folder/src/media.rs` (`MediaLink`:177, `parse`:201, `url`:241),
   `crates/app/src/media_links.rs` (opens local file, else Drive copy).
2. Adapt. Scheme `lifefs://call/<folder>/...`; the desktop UI may replace most uses.
3. `crates/core` (link type), `crates/desktop` (handler).
4. F14, F24.
5. None.
6. 501 lines. 1 evening.
7. Proven by hand. Bring: parse and url round trip.

### F26. Desktop shell: tray, notifications, settings window, updater, extension install

1. `crates/app/src/`: `tray.rs` (1,035), `meetings.rs`, `launch.rs` (LaunchAgent), `updates.rs`
   (hourly, signed), `settings_window.rs` (576, plain HTML), `meet_extension.rs` (folder copy,
   `chrome.runtime.reload()` after last call), `debug_mode.rs`, `main.rs`.
2. Rewrite UI in React (`docs/design.md`); lift updater, autostart, single-instance config.
3. `crates/desktop`, `apps/desktop-ui`.
4. F10, F5; roadmap phase 2.
5. Tray rows are computed from the in-memory board; see F10.
6. 2,474 lines. 5 evenings beyond the phase 2 shell.
7. Proven by hand; tray update and reboot checks are open. Bring: UI tests per screen state.

### F27. Call and host metrics

1. `crates/app/src/call_metrics.rs` (every 10 s, 1 s in a call; audio levels, self-speaking),
   `host_metrics.rs`, `host_power.rs`, `meet_telemetry.rs` (562, caption channel series);
   `crates/telemetry/src/metrics.rs`, `env.rs`.
2. Adapt into telemetry plus desktop samplers.
3. `crates/telemetry`, `crates/desktop`.
4. F1, F18, F9.
5. `MicNoiseFloor` and tallies in memory; fine as live state.
6. 1,469 lines (app side). 2 evenings.
7. Proven by metrics files in debug reports. Bring: sampler interval test.

### F28. Meet end-to-end driver

1. `tools/meet-e2e/run.mjs` (920, patchrome), `fake-mic.js`, `second-mc-meet.mjs`,
   `driving-meet.md` (traps).
2. Lift; port to TypeScript in phase 2 as `tools/e2e` (`just e2e meet`).
3. `tools/meet-e2e`.
4. F7, F8, F9; F21 for the video case.
5. None.
6. 1,051 lines. 1 evening.
7. It is the proof for F7 and F21. Run before each extension release.

## Recommended port order

1. F1 telemetry. Every later port logs through it and trace ids come from call and meeting ids.
2. F3 job lifecycle and lease. Roadmap phase 1 needs it, and it removes the six-column state first.
3. F4 transcript format and parsers. Pure code; fixtures written here feed F13 to F15.
4. F5 settings shape and D7 secrets. Steps 6 to 9 need config and tokens.
5. F8 native host. Small lift; the extension cannot talk to the desktop without it.
6. F7 extension (captions, chat, roster, queue). The main input of phase 3.
7. F9 browser call intake and F10 `Call` lifecycle together. Both define the `Call` enum; doing
   them apart means writing it twice.
8. F11 Slack huddle captions. Second input; reuses the `Call` enum from step 7.
9. F12 calendar source and match. Needed before extraction gives good titles.
10. F13 extraction with one runner (claude-code). Phase 3 cannot write useful notes without it.
11. F14 projector. Closes phase 3: notes in `~/knowledge` with edit-safe reruns.
12. F15 orchestration on the job runner. Wires 9 to 11; phase 3 done-when runs here.
13. F6 CLI subcommands for phase 3 (`ingest`, `reprocess`, `retry`, `list`, `extract`).
14. F2 detectors and replay. Before capture, so F18 lands with its problem checks.
15. F18 capture helper and supervisor (after the D3 spike). Phase 4 core.
16. F19 fault injection. Proves F18 and F2 together before any real call.
17. F16 STT fallback. Phase 5; needs stems from F18.
18. F27 metrics. Useful once capture runs; cheap.
19. F20 huddle video, then F21 Meet tab video. Phase 6; F21 needs F20's writer.
20. F22 finalize. Needs both video sources.
21. F23 retention. Needs finalize outcomes in the `Call` enum.
22. F24 Drive archive, then F25 deep links. Last: depends on every media state.
23. F26 desktop UI screens for calls, jobs and settings grow with each step above; F28 driver
    comes with step 6 and runs at each extension change after it.
24. F17 Wispr: never.

## Totals

About 72,500 lines (66,600 Rust, 4,800 extension JS, 1,100 tools). Excluding F17, about 109
evenings: phase 3 (F1, F3 to F15) 50, phases 4 and 5 (F2, F16, F18, F19, F27) 30, phase 6 (F20 to
F25) 23, desktop UI and e2e driver (F26, F28) 6. Test writing is inside each estimate.
