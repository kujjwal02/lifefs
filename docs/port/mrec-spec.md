# mrec port specification for lifefs

Test notes below are input for the hardening phase. The port writes no tests.

Source: `akaike-akshay-t/meeting-recording` at `e4a898c` (mrec 0.2.19), a private repo.
Paths below are relative to its root.
`E/` means `crates/engine/src/modules/`. Nothing in the clone was built or run.

Size column: prod LOC / test LOC (wc -l), then the port estimate in evenings of ~3 h ("ev").
Test counts are `#[test]`/`#[tokio::test]`/`it()` occurrences.

## 0. Cross-cutting findings

Licence

- The repo has no LICENSE file and `publish = false`. It is all rights reserved by Akshay (Akaike).
  "Lift as is" below means the design, constants and tests. Copying code needs the owner's written
  permission. Without it, reimplement from this spec (add ~25% to each estimate).
- Upstream notices to keep if code is copied: OpenWhispr MIT headers in
  `crates/detect/src/mapping.rs`, `crates/detect/src/mac.rs`,
  `helpers/capture-audio/Sources/CoreAudio.swift`. FluidAudio Apache-2.0 in `helpers/diarize` (keep
  `LICENSE-FluidAudio.txt`, mark changed files). The mrec permission preflight came from
  meeting-capture (MIT, Ujjwal's own repo).
- Models (downloaded, never bundled; pinned SHA-256 in `crates/models/src/catalogue.json`): Parakeet
  TDT 0.6B v3 and 110M EN: NVIDIA CC-BY-4.0, needs an attribution line in app notices. Silero VAD:
  MIT. Whisper ggml weights: MIT. pyannote segmentation 3.0: MIT. 3D-Speaker CAM++: Apache-2.0.
  Nemotron 3 Diarization Core ML: NVIDIA OpenMDW-1.1. VoxLock int8: Apache-2.0. The repo records
  licences only for the last four; add all to lifefs provenance with model-card links.
- cargo-deny: lifefs allows MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0. `whisper-rs` is
  Unlicense (`docs/provenance.md:120`), so Whisper needs a deny exception or stays out. sherpa-onnx
  (Apache-2.0), ONNX Runtime (MIT), zstd (BSD option) pass.

Engineering rules that force changes

- 29 mrec `.rs` files exceed the lifefs 400-line cap and 23 TS files exceed the 300-line cap (e.g.
  `E/recording/actor.rs` 626, `app/src/screens/today.tsx` 766, `app/src/index.css` 4727). Split each
  on port.
- mrec has no call enum and no job enum. Section 2 and 9 map them. Pure state machines already exist
  for detection (`crates/detect/src/lib.rs:93` `Transition`), hotkeys
  (`crates/dictation/src/hotkey.rs:100`), dictation (`crates/dictation/src/machine.rs:99`) and the
  updater (`app/src-tauri/src/updater.rs:13` `Phase`). Lift those shapes.
- Every pi call becomes an `AgentRunner` call. Roadmap puts runners in phase 9, but notes (phase 3)
  and echo reconciliation (phase 5) need one. Pull a minimal runner forward (order step 4).

Recommended `AgentRunner` shape (from the pi call-site survey)

- `run_typed<T: JsonSchema>(system, envelope, deadline) -> T`: notes, titles, speaker naming,
  duplicate reconciliation. Runner validates the schema and does one repair turn.
- `open_session(chat_id, tools) -> AgentSession` (streamed deltas and tool events): Ask only.
- Optional capabilities: `list_models` (pi only), warm process (dictation cleanup, 4 s budget).
- Shared `Failure` enum from `crates/pi/src/protocol.rs:181` (401/403 SignIn, 429 RateLimit, 408/5xx
  Unavailable; provider text discarded).

Open decisions (settle before dispatch)

1. Licence: ask the owner for permission, or clean-room from this spec.
2. Dictation in scope? No lifefs crate exists. This spec places it after phase 6.
3. Home for `SpeakerSeparation` trait (suggest `stt`) and the Nemotron Swift helper (suggest beside
   `lifefs-capture`, same build).
4. Call enum gap: mrec has `Failed{Finalize}`. Either the Job carries the failure and the Call stays
   `Finalizing`, or add `FinalizeFailed`. Recommend the first.
5. Ask tools as MCP on lifefs-server (works for claude-code, codex, pi), retiring `pi-extension/`.
6. Where Finalize runs: desktop (needs AVFoundation mix) before upload. Recommended.

## 1. Contract, transport, server skeleton

### 1.1 Method catalogue, scopes, error codes

- Source: `crates/proto` 3,264/200. `src/methods.rs:29` `trait Method`, `:59` `methods!`, `:78`
  `CATALOGUE`; `src/rpc.rs:36` `Scope`, `:163` `ErrorCode` (10 codes). 78 methods (68 unary, 10
  streams). Scope sets: 60 `[App]`, 9 `[App, AgentRead]`, 7 `[App, AgentControl]`, 2 retired
  `Source`.
- Mechanism: authorization once in the transport from the catalogue; handlers never check callers.
  Streams send a snapshot, then deltas. Unclaimed methods answer `not_implemented` at runtime.
- Port: adapt. axum routes + utoipa OpenAPI; scopes per route on the token. Drop `Source` scope,
  `extension.*`, `source.meet.*`, `providers.*`. Make the route table total (no runtime
  NotImplemented).
- Target: `core` (enums), `server`, `packages/api-client`. Depends on: nothing.
- Hidden state: retired enum variants still compile. Remove them.
- Size: 3,264/200, 3 ev. Tests: `crates/proto/tests/contract.rs` 8; port `:46` (agents never reach
  settings, secrets, deletion) as an OpenAPI scope test.

### 1.2 Socket transport, tokens, agent access off/read/control

- Source: `crates/rpc` 961/588. `server.rs:52` bind, `:288` dispatch; `lib.rs:40` `authorize`;
  `tokens.rs:70` `identify`. Access enum `crates/proto/src/settings.rs:433`.
- Mechanism: Unix socket 0600 in 0700 dir, peer uid must equal own uid, NDJSON
  `Hello{protocol, token,client}` -> `Welcome` within 5 s, constant-time compare (`subtle`) against
  3 x 32-byte base64url tokens. 128 connections, 64 calls and 32 streams per connection, 8-frame
  outbound queue (slow reader dropped), 4 MiB frames. Agent reaches AgentRead if access != Off,
  AgentControl only if Control; rechecked per call and per stream event. Token reset ends agent
  connections.
- Port: rewrite as HTTP bearer tokens hashed in Postgres; lift the authorize truth table and
  constant-time compare. Keep a Unix socket only if the desktop exposes local control to the CLI.
- Target: `server`. Depends on: 1.1.
- Hidden state: token files + in-memory generation counter + access in `settings.json`; in-memory
  `Connections` map. Replace with `api_tokens(scope enum, revoked_at)`.
- Size: 961/588, 3 ev. Tests: `crates/rpc/tests/transport.rs` 6, `connections.rs` 1,
  `E/core_tests.rs` 4.

### 1.3 Event bus, status board, streams

- Source: `crates/engine/src/bus.rs` 39 (`broadcast`, capacity 256), `status.rs` 95.
- Mechanism: write commits, then `meeting_changed`; watchers get `Ready` snapshot then deltas;
  lagged receiver ends the stream and the client re-lists. Meters use per-module streams.
- Port: adapt to Postgres `LISTEN/NOTIFY` fanned out over SSE; keep snapshot, deltas, re-list on
  lag. Derive status from tables, not a mutable board assembled from 7 owners.
- Target: `server`, `desktop` (local capture status). Size: 134/0, 1 ev. Tests: via library tests.

### 1.4 Engine skeleton, ports and fakes

- Source: `crates/engine/src/lib.rs:166` `Engine::start`, `ports.rs` 273 (`Recorder` :52,
  `Jobs` :96, `Pi` :108, `Speech` :168), `ports/fake.rs` 300, `db.rs` 221 (1 writer + 4 readers,
  `exclusive` :115).
- Port: rewrite into server/desktop composition roots. Ports become crate traits (`Source`,
  `SpeechToText`, `AgentRunner`). Lift the fakes pattern as is. `Db` -> `sqlx::PgPool`.
- Hidden state: `OnceLock` port registry, flock lock, `Db` gate (None writer = restore running).
- Size: 1,893/~200, 2 ev. Tests: `E/core_tests.rs` 4, `router.rs` 2, `db.rs` 2.

### 1.5 Settings

- Source: `crates/proto/src/settings.rs` 511 (14 groups, `validate` :464),
  `crates/engine/src/settings.rs` 220 (`update` :99), `home.rs:216` `atomic_write`.
- Mechanism: temp file, fsync, rename, fsync dir, 0600; validate, persist, publish on `watch`;
  unparsable file moved to `settings.invalid-<ms>.json`, defaults load.
- Port: adapt. Account settings as server rows (schemars-validated); device settings (mic, hotkey)
  as an atomic JSON file in `desktop`. One `validate` per struct at entry.
- Size: 731/0, 1.5 ev. Tests: 2 cases in `contract.rs`.

### 1.6 Logging and redaction

- Source: `crates/logging/src/lib.rs` 296 (`redacted` :284, panic hook :120).
- Mechanism: JSONL per program per day, 0600, fields named token/secret/key/authorization dropped,
  64 fields and 16 KiB per line max, panics fsynced, 14-day cleanup. No transcript or note text in
  logs.
- Port: adapt into `telemetry` as a tracing layer. Size: 296/92, 1 ev. Tests: `tests/logs.rs` 2.

## 2. Storage and jobs

### 2.1 Schema, SQLite to Postgres

- Source: `crates/store/src/schema.sql` 84, `lib.rs:69` `Store::open`. Tables: meetings, people,
  speakers, voiceprints, segments, notes, search_documents + search_fts, jobs, chats, chat_messages,
  dictations, source_evidence. Most rows keep a JSON `body` beside indexed columns.
- Port: adapt with layer split. Segments and media links are Observations; notes, titles, speakers,
  playback revisions are Derived records with `pipeline_version` and cited observation ids.
- Mapping: `user_version` -> `sqlx::migrate!`. WAL/pragmas -> drop. `BEGIN IMMEDIATE` ->
  `FOR UPDATE SKIP LOCKED`. FTS5 + 9 triggers -> generated `tsvector` + GIN. `bm25`/`highlight` ->
  `ts_rank_cd`/ `ts_headline`. JSON TEXT -> jsonb, but promote every state to a typed column.
  Voiceprint BLOB -> `vector(512)`. Unix ms INTEGER -> `timestamptz`. TEXT UUID -> `uuid`.
- Hidden state: `meetings.body.summary.state` duplicates the job row; `notes.body.edited` bool;
  `source_evidence('meeting_title','protected')` title marker (`crates/store/src/titles.rs:91`).
  Replace with `calls.state`, `note_revisions.author` enum, `title_source` enum.
- Size: 84 SQL, 1 ev for the first migration. Tests: `crates/store/tests/persistence.rs` 10,
  `validation.rs` 2.

### 2.2 Full-text search

- Source: `crates/store/src/search.rs` 161 (`expression` :11, `snippet` :61, `search` :99).
- Mechanism: input <= 4,096 bytes; every token quoted (no user operators), phrases kept, AND-joined,
  last term prefix `*`; order rank then id; limit 50 default, 200 max; snippet highlights as Unicode
  scalar offsets cropped around the first hit; fields title, transcript (with seq), note.
- Port: adapt to tsvector; lift parser rules and the scalar-offset snippet contract.
- Target: `store`, `server`. Size: 161, 1.5 ev. Tests: 2 inline (quoting, emoji/CJK offsets).

### 2.3 Durable leased job queue

- Source: `crates/store/src/jobs.rs` 217 (`lease_job` :101, `renew_job` :138, `fail_job` :168);
  `E/pipeline/runner.rs` 312 (`LEASE_MS=30_000` :29, `TICK` 250 ms :30, `MAX_ATTEMPTS=13` :33);
  `E/pipeline/queue.rs` 50.
- Mechanism: one row per meeting holding the current step. Lease in a transaction: oldest due row,
  owner `<worker>:<uuid>`, expiry now+30 s, renew every 10 s; every write fenced by id + owner +
  unexpired lease (0 rows = `LeaseLost`). Retry delay `min(1 s * 2^attempts, 1 h)`, 13 attempts,
  about 68 min total. Last step success or final failure deletes the row.
- Hidden state (job state over 5 columns + meeting JSON): Queued = owner NULL and due; Leased =
  owner set and unexpired; expired lease silently counts as Queued; WaitingRetry = owner NULL,
  attempts > 0, run_after in future; Succeeded and Failed = row deleted, outcome only in meeting
  JSON; Cancelled = not representable; `Skipped` indistinguishable from Done; progress in an
  in-memory `AtomicU8` (255 = unknown).
- Port: adapt. One row per (call, step) with `state` Job enum, `attempts`, `run_after`,
  `lease_token`, `lease_expires_at`, `last_error`, and `job_transitions` per step-function result.
  Never delete rows. Keep fencing, formula, 30 s lease, 10 s renew, 13 attempts.
- Target: `core` (Job enum, step fn), `store`, `server`. Size: 579/49, 3 ev.
- Tests: `E/pipeline/lease_tests.rs` 1, `E/pipeline/tests.rs` 14 (order, retry, fail, pause, delete
  mid-step), persistence jobs cases.

### 2.4 Pipeline order and reprocess

- Source: `crates/engine/src/pipeline.rs:13` `ORDER` = finalize, transcribe, diarize,
  match_calendar, identify_speakers, notes, export (`proto/src/meeting.rs:62` `ProcessingStep`);
  `E/pipeline/mod.rs:98` `reprocess`; `steps.rs` 296.
- Mechanism: one provider per step; missing provider = Fail(Unavailable). Meeting delete cancels the
  running step (2 s cleanup). Reprocess refused while recording; pauses runner if leased.
- Port: adapt. finalize on desktop; transcribe/diarize in `stt`; calendar match, speakers, notes in
  `pipelines/meetings`; export becomes `projector`. Reprocess = new Queued job with a new
  `pipeline_version`; old derived rows stay.
- Hidden state: pause `CancellationToken` + `PauseGuard` in memory; model as Leased -> Queued with
  reason.
- Size: 617/~760, 2 ev (runner shell). Tests: `E/pipeline/tests.rs` 14, `processed_tests.rs` 7,
  `transport_tests.rs` 1.

### 2.5 Meetings library CRUD

- Source: `crates/store/src/meetings.rs` 453 (`list_meetings` :119 cursor on started_at,id;
  `replace_transcript_and_playback` :185; `transcript` :299 paged by seq; `delete_meeting` :339);
  `E/library/meetings.rs` 257 (`delete` :109 refuses active recording; `resolve_media` :197 never
  trusts stored paths).
- Port: adapt to axum + Postgres; media path computed from id, never from the client.
- Size: 1,188 / 1,970, 4 ev. Tests: `crates/store/tests/notes.rs` 8, `persistence.rs` 10,
  `E/library/tests.rs` 9.

### 2.6 Backups and restore

- Source: `crates/backup` 994/500 (`create` :115, `verify` :174; `archive.rs` zstd 3 + per-entry
  SHA-256, manifest last; `restore.rs` journals `.restore-state`, `.restore-cleanup`);
  `E/library/{backups,schedule}.rs`; `crates/engine/src/maintenance.rs` 67 (recording vs restore
  RwLock).
- Mechanism: online DB snapshot + settings + optional media, verify by full decompress + checksums +
  `integrity_check`; restore takes a safety backup, rename-swaps, recovers at startup; daily at
  03:00, keep 7, off by default.
- Port: rewrite for server (`pg_dump -Fc` + object store). Lift the journal pattern only for the
  desktop outbox if it needs export. Restore guard becomes "no Call in Recording or Finalizing".
- Hidden state: journal marker files (make `RestorePhase` enum), in-memory `ScheduleState` (make
  `scheduled_runs` table). Size: 1,415/500, 2 ev. Tests: `tests/roundtrip.rs` 5, `hostile.rs` 3.

### 2.7 Media retention

- Source: `E/library/schedule.rs:97` `retention` (hourly), `E/library/meetings.rs:244`
  `remove_media`; `keep_media_days` default 30, range 1 to 3650, null keeps.
- Mechanism: pause queue, page 200 meetings, skip Recording/Processing, delete the whole
  `meetings/YYYY/MM/<id>` tree, clear media fields. Transcripts and notes stay.
- Port: adapt to a server scheduler job doing `Finalized -> Purged`; desktop deletes local copies
  after outbox ack. Hidden state: Purged = `media None && Ready`. Size: ~85, 1 ev.

## 3. Call detection and capture (lifefs phase 4)

### 3.1 Mic-holder call detection

- Source: `crates/detect` 499/258. `Detector` `lib.rs:111`, `update` :124, `CoreAudioProbe`
  `mac.rs:35`, `classify` `mapping.rs:53`, `decide` :94. Loop `E/sources/detection.rs:31`.
- Mechanism: poll `kAudioHardwarePropertyProcessObjectList` every 1 s; read PID, bundle id,
  `kAudioProcessPropertyIsRunningInput`. Bundles coalesce to parent at dot boundary (`us.zoom.xos`,
  `com.microsoft.teams2`/`.teams`, `com.tinyspeck.slackmacgap`, `com.apple.FaceTime`,
  `com.cisco.webexmeetingsapp`, `Cisco-Systems.Spark`). Start after 3 s continuous input, end after
  10 s absent; clock gap > 5 s resets dwell; backwards clock errors. Ignores own bundle, CoreSpeech,
  Siri, browsers. Max 4,096 processes.
- Port: lift `Detector` and `decide` as pure code; rename self-exclusion prefix.
- Target: `core` (pure), `capture` or `desktop` (probe), `sources/call-audio` (loop). Depends on:
  none.
- Hidden state: `Candidate{since, absent_since, call}` encodes Dwelling/Active/Ending; make a
  `CandidateState` enum. Size: 499/258, 1.5 ev. Tests: `crates/detect/src/tests.rs` 6.

### 3.2 Per-app policy and "Record this call?" prompt

- Source: `E/sources/detection.rs` 268 (`sample` :71, `start_call` :182, `respond` :204);
  `DetectionSettings` `proto/src/settings.rs:128`; UI `app/src/screens/floating.tsx` 149.
- Mechanism: Off/Ask/Auto per app, defaults enabled + Ask + `stop_when_call_ends=true`. Ask emits an
  event, shows a 420x520 transparent non-focusing panel and a notification. Answers: Record, Not
  now, Always for this app (writes Auto), Never ask (writes Off). Any active recording resolves all
  prompts. Call end stops only the recording started for that detection.
- Port: adapt. Prompt as a desktop window bound to the Call enum; response via Tauri command.
- Hidden state: in-memory `pending`, `active`, `recorded` maps (detection.rs:20) are the Detected
  state and die on restart. Persist a Call row with state `Detected`.
- Size: 377/291 (+ UI 149/152), 2 ev. Tests: `E/sources/tests.rs` 3, `lifecycle_tests.rs` 3,
  `floating.test.tsx` 3.

### 3.3 Two-track audio capture helper

- Source: `helpers/capture-audio/Sources` 724 Swift (`SystemCapture` CoreAudio.swift:114,
  `MicrophoneCapture` Microphone.swift:7, `WAVWriter` PCM.swift:38); `crates/audio` 658
  (`AudioRecorder` process.rs:116, `Command`/`Event` protocol.rs:95/135); `E/recording/capture.rs`
  186.
- Mechanism: JSON lines. Commands `start{folder, mic{device_uid}, system{all|apps}}`, `pause`,
  `resume`, `stop`, `list_devices`, `probe_system_audio` (300 ms fileless tap). Events `started`,
  `levels` 10 Hz, `problem{no_microphone|no_system_audio|dropped_audio}`, `paused`, `resumed`,
  `stopped`. System track: `CATapDescription` mono private tap over the app's process tree,
  re-resolved each second, inside a private aggregate device; `all` for manual. Mic via
  AVAudioEngine by UID. 48 kHz mono s16 WAV, 0600. Input line 16 KiB, output 256 KiB, meters dropped
  under backpressure.
- Port: lift the Swift helper (rename bundle ids); adapt the Rust client into `capture`. Must be
  spawned by the desktop app so TCC grants attach to one app. meeting-capture has a competing
  helper; roadmap says pick one after a `kill -9` spike.
- Depends on: permissions (3.10). Size: 1,669/538, 3 ev.
- Tests: `crates/audio/tests/client.rs` 14 (uses a Python fake helper; rewrite as a Rust fake bin),
  Swift `SelfTest.swift` 37 checks.

### 3.4 Crash-safe WAV, gap fill, helper restart, mic recovery

- Source: `Timeline.swift:10` `plan`, `MicrophoneRecovery.swift:6`, `PCM.swift:58` `checkpoint`,
  `crates/audio/src/process.rs:287` `restart`, `E/recording/state.rs:165` `recover`.
- Mechanism: WAV header rewritten and fsynced every 96,000 frames (2 s). Gaps > 20 ms silence-filled
  up to 10 min; overlaps > 20 ms trimmed; host-time cursor prevents drift. Mic rebuilds only on
  device change, stopped engine, or 3 s without buffers (0.2.18 fix: ignore config notifications).
  Client restarts the helper once on EOF or 10 s silence into `segment-<random>/`, replays pause; a
  second failure ends capture. Manifest `recording.json` saved every 1 s. On launch, open recordings
  move to Finalize.
- Port: lift helper logic; manifest JSON becomes typed desktop SQLite rows.
- Hidden state: `segments.len() > 1` means restarted; `open_pause` means paused at crash. Use
  `CaptureSegment` and `PauseSpan{start, end?}` rows. Size: ~150 engine extra, 2 ev.
- Tests: 4 in `E/recording/tests.rs` (restart once, stall recovery, second stall, shutdown
  recovery).

### 3.5 Recording session: start, pause, resume, mark, stop, live view

- Source: `E/recording/actor.rs` 626 (`run` :70, `begin` :169, `tick` :497, `mark` :549,
  `finish` :584), `mod.rs` 287, `state.rs` 221 (`Manifest` :33). UI `app/src/screens/live.tsx` 564.
- Mechanism: one select loop owns audio, video, 100 ms tick, 32-slot command queue. Start validates
  title <= 500 chars, resolves calendar occurrence (5 s), creates 0700 folder, replies after helper
  `started` (12 s). Pause replies on helper ack (12 s). Mark label <= 200 chars at pause-excluded
  timeline ms, max 20,000. Max duration 7 days. Live broadcast ring 256, levels 10 Hz. Stop drains
  helpers (2 s each + 500 ms) and queues Finalize durably.
- Port: rewrite. Desktop `CaptureSession` enum (Starting, Recording, Pausing, Paused, Resuming,
  Stopping) and server Call enum with a pure `step` in `core`.
- Call mapping (mrec has no enum): Detected = in-memory detection maps. Recording = `Option<Active>`
  Some + not paused + DB `Recording`. Paused = `LiveRecording.paused` + `Manifest.open_pause`, DB
  still `Recording`. Ended = no state (ended_at set and step Finalize before lease). Finalizing =
  `Processing{Finalize}` leased. Finalized = later step or Ready with media. Archived = none.
  Purged = media None + Ready. Other state fields: `Active.start_reply`, `pause_reply`,
  `acknowledgement_due`, `video`, `silence`, `problems`, maintenance guard.
- Depends on: 3.1 to 3.4, 3.7. Size: 1,134/588 (+ live UI 564), 5 ev.
- Tests: `E/recording/tests.rs` 11 (lifecycle with pause/marker/finalize, title protection, restore
  refusal, missing helper, slow subscriber, video survives pause).

### 3.6 Silence watchdog

- Source: `E/recording/silence.rs` 71 (`observe` :15), `actor.rs:497`.
- Mechanism: both meters <= 0.01 for 300 s of fresh samples (gap > 1 s, NaN, rewind reset) raises
  `BothTracksSilent` once per quiet stretch + notification; never auto-stops. Reset on pause,
  resume, helper restart, `keep_going`. Separate warning after 60 s without system audio > 0.01.
- Port: lift as is into `core`. Size: 35/36, 0.5 ev. Tests: `silence.rs` 2.

### 3.7 Video window capture, selection, mux

- Source: `helpers/capture-video` 681 Swift; `crates/video` 805 (`select_window` selection.rs:22,
  `call_title` :76, `VideoRecorder` client.rs:50).
- Mechanism: ScreenCaptureKit single window, H.264 MP4 15 fps, width <= 1920, letterboxed, last
  frame repeated; `stalled` after 3 s invisible. Selection: exact bundle+PID, unique bounds hint
  within 3 pt, per-app title rule (Zoom "zoom meeting", Slack "huddle"), largest area, smallest id;
  Meet/Manual get none; never switches windows. Helper `mix` (1 to 64 inputs, gain 1/n, AAC) and
  `mux` with offsets, 300 s watchdog.
- Port: lift helper and selection; client into `capture`. lifefs also wants Meet tab video from the
  extension (meeting-capture), which mrec lacks.
- Hidden state: `recording.video` bool + `Option<VideoRecorder>`; make `VideoTrack` enum (Off,
  Starting, Recording, Stalled, Failed). Size: 1,486/550, 3 ev.
- Tests: `selection.rs` 6, `crates/video/tests/client.rs` 6, `mix.rs` 1, `races.rs` 1, Swift
  self-tests.

### 3.8 Finalize: align, mix `audio.m4a`, mux `call.mp4`

- Source: `E/recording/finalize.rs` 420 (`run` :32, `prepare_tracks` :241);
  `crates/engine/src/media.rs` 57.
- Mechanism: hard-link raw to `original-*.wav` once; stream 4,800-frame blocks onto one timeline at
  segment offsets, silence-fill gaps, equal length; refuse non 48 kHz mono s16 and unindexed
  segments; temp + fsync + rename; then `mix` and optional `mux` with `video_offset_ms`.
- Port: adapt. Runs on desktop before upload. Write `mic.aligned.wav` instead of overwriting
  `mic.wav`.
- Hidden state: raw vs aligned inferred from `original-*` existence; `has_video` from file
  existence. Use Call `Finalizing -> Finalized` and a media manifest row. Size: 420, 3 ev.
- Tests: finalize cases in `E/recording/tests.rs` (aligned gaps, idempotent, originals kept,
  cancel).

### 3.9 Desktop home layout and lock

- Source: `crates/engine/src/home.rs` 269 (`meeting_folder` :59, `acquire` :183,
  `atomic_write` :216).
- Mechanism: 0700 dirs, 0600 files, symlink components refused, media path computed from UTC start
  and id, flock single engine, 0.1 data renamed to `-legacy`.
- Port: adapt for the desktop data dir; drop the 0.1 migration; use SQLite `user_version`.
- Size: 247/22, 1 ev. Tests: `home.rs` 1, `maintenance.rs` 1.

### 3.10 macOS permissions and login item

- Source: `crates/permissions` 804/315 (`request` lib.rs:190, `preflight` mac.rs:52, `read_child`
  mac.rs:115, marker.rs, `set_login_item` lib.rs:369).
- Mechanism: 7 permissions. Mic, calendar, notifications via public APIs. System audio, screen,
  Accessibility, Input Monitoring via private `TCCAccessPreflight` in a short-lived child of the app
  binary (3 s deadline, 1 s cache) because macOS caches per process. Unreadable = Unknown. Request
  always calls the API first, records it in `permissions-asked`, opens the Settings pane on repeat.
  System audio request = helper probe. Login item via `SMAppService`.
- Port: adapt into `desktop`. Size: 804/315, 3 ev. Tests: `permissions/src/tests.rs` 9.

## 4. Local speech (lifefs phase 5)

### 4.1 Model catalogue and installer

- Source: `crates/models` ~1,160/705 (`download_model` download.rs:62, `resumable` :380,
  `publish` :393, `extract` install.rs:79); `E/speech/models.rs` 304.
- Mechanism: 10 pinned entries (URL, SHA-256, size, kind file/tar_bz2/multipart). HTTPS only; resume
  `.id.part` with `Range` and exact `Content-Range` check; free space >= 2.5x; verify then extract
  to same-volume temp, fsync, atomic rename; archives <= 4,096 entries, <= 4x expansion, no links or
  traversal; per-id `fs2` lock; cancel keeps partial; bad checksum deletes it.
- Port: lift as is into `stt`; UI in desktop. Hidden state: `.part`/`.lock` files and in-memory
  `ModelState` + `Usage` refcount; use `ModelInstall` enum (NotInstalled, Downloading, Verifying,
  Installed, Failed, Cancelled) in a desktop `model_installs` table. Size 2 ev.
- Tests: `download/tests.rs` 12, `catalogue.rs` 1, `E/speech/model_tests.rs` 1.

### 4.2 ASR: Parakeet, Whisper, Silero VAD

- Source: `crates/asr` ~850 (`Transcriber` trait lib.rs:100, `VadTranscriber` vad.rs:82,
  `lexical_words` parakeet.rs:100, `streaming::Session` streaming.rs:19).
- Mechanism: 16 kHz mono f32, cap 6 h. Silero threshold 0.5, min silence 0.5 s, min speech 0.15 s,
  native max 28 s, hard 30 s split. Parakeet: sherpa-onnx transducer, CPU, 4 threads, greedy, word
  timing from merged subwords. Whisper: whisper-rs Metal, no word timing. Streaming: partial every
  1.5 s max, 0.5 s silence finalises.
- Port: lift as is behind `SpeechToText` (local provider). Whisper subject to the cargo-deny
  exception.
- Size: ~850/129, 1.5 ev. Tests: `audio.rs` 3, `parakeet.rs` 1, `vad.rs` 1, `tests/live.rs` 3
  (ignored).

### 4.3 Transcriber worker process

- Source: `crates/transcriber` ~2,200 (`Command` protocol.rs:28, `Worker::handle` worker.rs:51,
  `confine` :262); engine client `E/speech/{client,pool,port}.rs` (`COMMAND_TIMEOUT` pool.rs:8).
- Mechanism: JSON lines <= 4 MiB; `ping, load, transcribe, stream_open/audio/close` (base64 s16le <=
  32,000 B), `diarize, embed, voices, isolate, prepare, shutdown`. One job per worker; fresh process
  per file job; streams reuse a warm one. Deadlines: ping 30 s, load/stream 120 s, file 2 h; idle
  expiry 600 s. Cancel = kill and reap. Crash isolation for native ONNX/whisper code.
- Port: adapt (keep bin and protocol; client moves to the STT job host; own error enum).
- Size: ~2,200/1,030, 3 ev. Tests: `transcriber/src/tests.rs` 6, `prepare.rs` 1, `E/speech/tests.rs`
  5.

### 4.4 Hosted STT (Deepgram stub)

- Source: `crates/providers` 1,163/574, linked nowhere. `deepgram.rs:52` `transcribe`, `:129`
  `parse`.
- Mechanism: POST
  `/v1/listen?model=nova-3&smart_format=true&language=<code|multi>&mip_opt_out=true [&diarize_model=v2]`,
  streamed multipart upload, word timings and speaker ids; errors from status + code, never provider
  text; `ApiKey` never logged.
- Port: adapt into `stt` behind `SpeechToText` with `transient()` retries. meeting-capture's
  per-5-minute-window fallback decides when to call it. Size 1.5 ev. Tests: `src/tests.rs` 10.

### 4.5 Diarization: pyannote + CAM++

- Source: `crates/diarize/src/lib.rs` 483 (`DEFAULT_CLUSTER_THRESHOLD` :29, `diarize` :128,
  `voices` :195, `centroid` :247).
- Mechanism: sherpa-onnx offline, <= 2 h, cosine cutoff 0.60 or known count 1 to 64; speakers
  renumbered by first appearance. Centroid = duration-weighted mean of normalised embeddings from <=
  3 longest clean turns (last 8 s each, overlap excluded, >= 1.5 s or empty). CAM++ 512 dims.
- Port: lift as is into `stt` behind a `SpeakerSeparation` trait (decision 3).
- Size: ~600/180, 1 ev. Tests: `lib.rs` 3, `tests/live_synthetic.rs` 2 (ignored).

### 4.6 Nemotron 3 diarization helper (Swift, Core ML)

- Source: `helpers/diarize/Sources` ~1,900 Swift; routing `E/speech/separation.rs` 219
  (`separate` :14).
- Mechanism: protocol subset (ping, diarize, shutdown); up to 8 speakers with overlap, <= 6 h; cold
  Core ML compile 14 to 18 s and ~500 MB. Engine validates labels 0..7, <= 100,000 turns, then asks
  the Rust worker `voices` for CAM++ centroids when <= 2 h.
- Port: lift as is (FluidAudio Apache-2.0 notices, model OpenMDW-1.1). Hidden state: missing
  `speakers.separation` means pyannote; make a required enum (Nemotron, Pyannote).
- Size: ~2,120/1,190, 1.5 ev. Tests: Swift self-test (269 checks), `separation_tests.rs` 2.

### 4.7 Cross-track echo reconciliation (LLM judged)

- Source: `crates/pi/src/duplicates.rs` 373 (`SYSTEM` :23, `validate_duplicates` :88,
  `reconcile_duplicates` :149); `E/pipeline/reconcile/mod.rs` 200 (`validate` :43);
  `reconcile/audit.rs` 137.
- Mechanism: text only. Chunks of <= 32 mic targets with +-5 s context, <= 1,024 context lines,
  prompt <= min(0.6 x context window, 256 KiB), halve on overflow. Per chunk 2 min, 1 repair, reply
  <= 32 KiB, each decision cites the exact whole mic segment and 1 to 16 system seqs within 5 s. Run
  limit 20 min. Validator refuses mutes overlapping preserved mic speech. No fallback: failure
  publishes nothing. Receipt `asr-audit/<sha256>.json` (algorithm
  `pi-whole-microphone-segments-v1`).
- Port: adapt. `AgentRunner::run_typed` with `{duplicates: [DuplicateMicSpan]}`; validator pure in
  `core`; receipt becomes a derived record. mrec deleted its ordered-word matcher because it removed
  genuine local "yes" and repeats. Keep meeting-capture's 0.4 s word drop only on the Deepgram path
  as a separately versioned pre-filter, never as a fallback.
- Depends on: 4.2 on both tracks, AgentRunner. Size: ~710/~130, 2.5 ev.
- Tests: `reconcile/tests.rs` 4, `duplicates.rs` 2.

### 4.8 Playback revisions and trailing-silence trim

- Source: `E/pipeline/playback.rs` 421 (`prune` :33, `mute` :337), `tail.rs` 189 (`end` :19);
  `crates/store/src/meetings.rs:185`.
- Mechanism: new `playback-<uuid>/` with mic zeroed on validated spans, optional tail trim, AAC mix,
  offset-preserving video remux; transcript and pointer publish in one transaction; unpublished dirs
  pruned per attempt. Tail: sample > 32 (-60 dBFS) is sound; end = max(last + 1 s, transcript end +
  250 ms); trim only if >= 5 s removable; never trim all-silent audio.
- Port: adapt. Originals stay immutable; `playback_revisions` table with `PlaybackRevision` enum
  (Preparing, Published, Superseded, Discarded). Size: ~610, 2.5 ev.
- Tests: `E/pipeline/playback_tests.rs` 4, `tail.rs` 2.

### 4.9 Self-voice isolation (VoxLock) and sample recorder

- Source: `crates/transcriber/src/isolation.rs` 292; `E/speech/enrollment.rs` 281 (`validate` :35,
  `enroll` :88); `E/speech/recording.rs` 301; `E/pipeline/isolation.rs` 48; UI
  `app/src/screens/settings/{self-voice,voice-sample-recorder}.tsx`.
- Mechanism: opt-in, default off. Reference: separately consented mono 16 kHz s16 WAV, 3 to 30 s, <=
  1 MiB, >= 1 s audible, excluded from backups. VoxLock over the 48 kHz mic with one streaming state
  and delay-compensated FIR 48 -> 16 kHz into a fresh per-attempt mic file. Recorder: one session,
  UUID-fenced stop, 30 s cap, unsaved until `enroll`.
- Port: adapt (recorder in `capture`, reference as a server blob + consent row). Do last; it can
  suppress real speech. Hidden state: file existence = enrolled; use `SelfVoiceReference` enum.
- Size: ~920/434 (+ UI 392), 3 ev. Tests: `E/speech/recording_tests.rs` 7, `enrollment.rs` 2,
  `isolation.rs` 2, `self-voice.test.tsx` 11.

## 5. Speakers and people (phase 5)

### 5.1 Segment-to-speaker alignment

- Source: `crates/speakers/src/alignment.rs` 256 (`assign_segments` :44).
- Mechanism: max union overlap wins, ties to lowest index; mic is `me`, cluster n is `s{n+1}`, no
  overlap is `unknown`; with word timing, split on speaker change. Mic after reconciliation is
  labelled `me` without acoustic check.
- Port: lift as is into `core`. Hidden state: `diarization.json` in the meeting folder -> derived
  record.
- Size: 256 incl. tests, 0.5 ev. Tests: 3 inline.

### 5.2 Voiceprints and identification

- Source: `crates/speakers/src/voice.rs` 336 (`MATCH_THRESHOLD=0.65` :10, `MATCH_MARGIN=0.08` :12,
  `MAX_MEETING_INFLUENCE_MS=60_000` :14, `match_voiceprints` :99, `update_voiceprint` :166);
  `evidence.rs` 358 (`fuse_evidence` :109); `E/speakers/identify.rs` 567 (`identify` :215).
- Mechanism: cosine, same model id + dimension, score >= 0.65 and lead >= 0.08, greedy one person
  per speaker. Score >= 0.95 gives an unconfirmed label; 0.65 to 0.95 a suggestion. Enrollment only
  on explicit assign/merge with "remember voice"; duration-weighted mean capped at 60 s per meeting;
  once-per-meeting/person/model receipt. Evidence fusion (timed sources >= 1 s and >= 60% coverage,
  confidence 0.55 + 0.35 x coverage capped 0.90, calendar 0.35 for a lone attendee) is idle in mrec
  since captions were removed; lifefs Meet and huddle captions revive it.
- Port: adapt. Pure fns to `core`; `voiceprints vector(512)` in Postgres; threshold logic in Rust,
  not SQL.
- Hidden state: suggestion/auto/confidence in speaker JSON; receipts and Unknown in
  `source_evidence`. Use `SpeakerIdentity` enum (Unassigned, Suggested, AutoLabelled, Confirmed,
  MarkedUnknown) and a `voice_enrollments` table.
- Size: ~1,500/~1,500, 3.5 ev. Tests: `voice.rs` 4, `speakers/tests/evidence.rs` 7,
  `E/speakers/tests.rs` 5, `cross_meeting_tests.rs` 2, `boundary_tests.rs` 3, `live_voice_tests.rs`
  1 (ignored).

### 5.3 Speaker naming suggestions (LLM)

- Source: `crates/pi/src/naming.rs` 305 (`validate_names` :88); `E/speakers/naming.rs` 168.
- Mechanism: unnamed non-self speakers only; <= 64 speakers, 32 sampled lines each; reply
  `{names:[{speaker,name,confidence,seqs 1..8}]}` <= 32 KiB, 1 repair, 5 min; >= 0.6 becomes a
  suggestion, never an assignment.
- Port: adapt to `run_typed`. Hidden state: two bools gate it; use one enum (Off, Suggest).
- Size: ~470/648, 2 ev. Tests: `naming_tests.rs` 6, `naming_step_tests.rs` 8.

### 5.4 Speaker merge and aliases

- Source: `crates/store/src/speaker_merge.rs` 163 (`merge_speakers` :47); `E/speakers/merging.rs`
  87; alias reapply `identify.rs:225-298`.
- Mechanism: merge two remote labels in one meeting after confirmation; move lines, union talk time,
  refuse mic/self; up to 1,024 aliases reapplied after re-alignment. Known gap: aliases break when
  re-diarization renumbers clusters.
- Port: adapt; `speaker_aliases` table; merge writes a new derived speaker revision.
- Size: ~340/595, 1.5 ev. Tests: `merge_tests.rs` 4, `store/tests/support/note_speakers.rs`.

### 5.5 People

- Source: `crates/store/src/people.rs` 253, `speaker_state.rs` 397 (`ensure_self_person` :19,
  `forget_person_voice` :213); `E/speakers/people.rs` 299. UI `app/src/screens/people.tsx` 518.
- Mechanism: people(id, name, email, is_self); self from `NSFullUserName` or "Me", undeletable;
  merge remaps assignments and averages compatible voiceprints; delete nulls speaker links.
- Port: adapt; merge with cross-source people (phase 8). Unique partial index for one self row.
- Size: ~1,020/676 (+ UI 518), 2.5 ev + 1.5 ev UI. Tests: `store/tests/speaker_state.rs` 11.

## 6. LLM work, notes, Ask (phases 3, 6)

### 6.1 Agent process launch (pi runner and login env)

- Source: `crates/pi` client.rs 524 (`spawn` :104, `complete` :393), protocol.rs 483, discovery.rs
  204, environment.rs 145 (`LoginEnvironment::cached` :31).
- Mechanism: capture env once via `$SHELL -l -i -c` printing a marker then `/usr/bin/env -0` (30 s,
  <= 4,096 keys, needs PATH); apply with `env_clear` to every child. pi flags:
  `--mode rpc --no-mcp --no-skills --no-prompt-templates --no-context-files`
  `--no-themes --no-approve --system-prompt`,
  then `--no-tools` or `--tools <list> -e <ext>`, session flags, `--provider/--model`; cwd `/`;
  `PI_TELEMETRY=0`. Extension UI requests answered `{"cancelled":true}`. Line cap 8 MiB (README says
  4 MiB; code wins), command 1 min, idle 10 min.
- Port: adapt into `agents`. Env capture is needed by claude-code and codex runners too.
- Hidden state: `OnceCell` caches failure until restart; use
  `AgentEnvironment {Unknown, Captured, Failed}` with refresh. Health cache 10 min -> `RunnerHealth`
  column.
- Size: 1,471/958, 4 ev (+2 for claude-code and codex). Tests: `crates/pi/tests/integration.rs` 15,
  `lifecycle.rs` 3, `policy.rs` 3, `protocol.rs` 4 (fake pi is Python; rewrite as a Rust fake bin).

### 6.2 Note generation with citations

- Source: `crates/pi/src/notes.rs` 644 (`NOTE_SYSTEM` :25, `write_meeting_note` :248, `group` :420,
  `valid_references` :481), `note-schema.json` 38; step `E/assistant/steps.rs:48`.
- Mechanism: user message is a JSON envelope
  `{operation: note|summarize_chunk|combine_summaries, facts, style_instructions,`
  `source_data, output_bytes, repair}`;
  transcript is data, never instructions. Schema: title 1..120, summary, decisions, open_questions,
  my_commitments `{text <= 4000, seqs <= 64}`, action_items `{text, owner, due, seq}`, <= 64 each.
  Bad seqs dropped, never remapped. Chunk when estimate > 60% of context; reduce must shrink. Limits
  16 MiB, 100k segments, 256 chunks, 20 min per generation, 1 h overall.
- Port: adapt to `run_typed` with a schemars `NoteReply`; seq -> utterance observation id; note is a
  derived record. Merge with meeting-capture extraction and quote check (phase 3).
- Hidden state: skip logic over `notes.enabled`, empty transcript, `edited` bool. Use
  `NoteState {NotRequested, Pending, Generated, UserEdited, Skipped(reason)}`.
- Size: 851/~590, 4 ev. Tests: `notes.rs` 6, `E/assistant/tests.rs` 5.

### 6.3 Stable speaker refs in notes

- Source: `notes.rs:507` `valid_key`, prompt `:47-53`; `crates/store/src/note_speakers.rs` 94
  (`hydrate_note` :16); `E/assistant/note_speaker_tests.rs` 96.
- Mechanism: notes write `[speaker:KEY]`; only keys present in this transcript; titles may not
  contain markers; names resolved at read time; missing = "Unknown speaker"; exports are name
  snapshots.
- Port: adapt; parser in `core`, resolution in `projector`. Size: ~190, 1 ev (rest in 5.3).

### 6.4 Auto titles and title ownership

- Source: `crates/store/src/titles.rs` 90 (`has_default_meeting_title` :23,
  `save_generated_note` :39).
- Mechanism: title from the final reduce pass; trimmed, <= 120 bytes, no controls or bidi marks
  (U+202A..202E, 2066..2069, 200E, 200F, 2028, 2029). Applied only to unprotected placeholders
  ("Recording", "Call", empty) with no calendar event and no concurrent rename.
- Port: adapt; `title_source` enum {Placeholder, Calendar, Generated, User}.
- Size: 90/464, 1 ev. Tests: `crates/store/tests/titles.rs` 4, `E/assistant/title_tests.rs` 4.

### 6.5 Note corrections (conflict-checked literal edits)

- Source: `crates/store/src/notes.rs` 326 (`revision` :10, `read_note` :17, `edit_note` :69);
  `docs/note-corrections.md`.
- Mechanism: revision = SHA-256 of the whole hydrated note. Read pages 1..2,000 scalars, offset <=
  262,144. Edit `{expected_revision, old_text, new_text, expected_occurrences 1..1000}`, single
  line, <= 4,000 bytes, exact non-overlapping literal matches; syntax spans protected; action fields
  patched too; note marked edited. Needs Control scope for agents. CLI exit codes 2..6, 130.
- Port: adapt; append-only `note_revisions` insert under `SELECT ... FOR UPDATE`.
- Size: 326/319, 2 ev. Tests: `E/assistant/note_edit_tests.rs` 3,
  `crates/cli/tests/support/note_edits.rs`.

### 6.6 Markdown export

- Source: `E/assistant/export.rs` 189 (`safe_name` :30, `export_note` :61).
- Mechanism: `YYYY-MM-DD Title.md`, atomic 0600 write; receipt `{path, sha256}`; refuses to
  overwrite a file it does not own or that changed.
- Port: rewrite into `projector`; receipts to a `projection_files` table. Combine with
  meeting-capture section markers and per-section hashes. Size: 189, 1 ev.

### 6.7 Ask: chat over meetings

- Source: `E/assistant/ask.rs` 584 (`Chats` :86, `turn` :341, `citations` :536);
  `crates/pi/src/tasks.rs` (`ASK_SYSTEM` :17, `AskSession` :103);
  `crates/store/src/conversations.rs` 165; UI `app/src/components/ask/*` 1,959.
- Mechanism: one agent session per chat, resumable session id; max 3 live children, idle expiry 600
  s. Envelope `{question, meeting_ids, attached_meeting_ids}`; <= 20 meetings, <= 4 images (sniffed
  PNG/JPEG/GIF/WebP, 2 MiB each, 3 MiB total). Events Delta, ToolStart, ToolEnd, MessageEnd,
  Settled, Error; <= 64 steps; turn 30 min, 512 KiB. Citations `[meeting:<uuid>:seq:N]` checked
  against the store.
- Port: adapt to `AgentSession`; chats in Postgres; stream over SSE.
- Hidden state: in-memory `Entry{session, cancel, used}`; UI keeps 6 `useState`s for one lifecycle.
  Use `ChatTurn {Idle, Running, Cancelling, Failed}` column, `chat_steps` rows, `AskTurn` union in
  UI.
- Size: 1,157/584 + UI 1,959/34, 5 ev + 4 ev UI. Tests: `E/assistant/tests.rs` 5, pi integration Ask
  cases, `conversation.test.tsx` 1.

### 6.8 Ask tools (pi-extension) and MCP server

- Source: `pi-extension/src` 485/491 (`tools.ts`, `socket.ts`); `crates/cli/src/mcp.rs` 417
  (`MAX_RESULT_CHARS=32_000` :14, `MAX_CALLS=8` :17).
- Mechanism: Ask tools search_meetings, list_meetings, get_meeting, get_transcript, get_note,
  edit_note over the socket with the agent token. MCP stdio (protocol versions 2024-11-05 to
  2025-11-25) adds status, list_people, live_state, start/stop/pause/resume/mark_recording,
  rename_meeting. Results truncated with a "smaller page" notice.
- Port: rewrite both as one MCP server on lifefs-server (decision 5) plus a stdio shim in `cli`;
  re-evaluate `rmcp`. Keep bounds and "pass the token path, not bytes".
- Size: 902/491, 3.5 ev. Tests: `tools.test.ts` 15 (port to Rust handler tests), MCP cases in
  `crates/cli/tests/engine.rs`.

### 6.9 CLI

- Source: `crates/cli` 1,321/1,034 (`command.rs:209-308` command table, `connection.rs:77`
  auto-launch).
- Commands: status, meetings list/show/transcript/note/note-page/edit-note/search/rename/delete,
  record start/stop/pause/resume/mark, people, models, backups, settings get/set, dictation history,
  open, quit, `--json`.
- Port: rewrite with clap over the api-client; lift the command table and formatters.
- Size: 2 ev. Tests: `tests/engine.rs` 8, `lifecycle.rs` 2, `format.rs` 3.

## 7. Calendar (phases 3, 6)

### 7.1 Calendar read and conference links

- Source: `crates/calendar` 805 (`event_is_relevant` lib.rs:165, `map_event` mac.rs:181,
  `conference_links` links.rs:34, `meet_code` :110).
- Mechanism: EventKit, window <= 7 days, <= 5,000 events; skip all-day, cancelled, self-declined,
  resource-only; strip rooms. Links: HTTPS only, no userinfo/ports/backslashes, hosts
  meet.google.com (code `abc-defg-hij`), zoom.us + subdomains, teams.microsoft.com/teams.live.com,
  *.webex.com.
- Port: lift `links.rs` and `event_is_relevant` into `core`; rewrite the reader as
  `sources/google-calendar` (`singleEvents=true`, `conferenceData.entryPoints`); EventKit later in
  desktop.
- Size: 805, 3 ev Google + 2 ev EventKit. Tests: `lib.rs` 4, `links.rs` 4.

### 7.2 Calendar match and Today agenda

- Source: `crates/calendar/src/matching.rs` 92 (`match_event` :20); `E/speakers/calendar.rs` 301
  (`recording_event` :65, `compatible` :158, `MatchCalendar::run` :213).
- Mechanism: at capture start an explicit occurrence wins, else a unique compatible event ongoing or
  starting within 10 min. Post-call: +-15 min, same platform link required for known call apps
  (Slack/FaceTime never match, Manual any), rank Meet code or URL equality, then overlap, start, id.
  Upcoming: now-30 min to now+24 h, <= 20.
- Port: lift as pure `core` fns over calendar Observations; step in `pipelines/meetings`.
- Hidden state: `calendar_event` option + title equality; use
  `CalendarLink {Unlinked, Explicit, Matched, Ambiguous}`. Size: 393/554, 2 ev. Tests: `matching.rs`
  1, `calendar_matching_tests.rs` 5, `upcoming_tests.rs` 4.

### 7.3 Calendar reminders

- Source: `E/speakers/reminders.rs` 460 (consts :25-32, `Ledger::claim` :91, `due` :436).
- Mechanism: poll 15 s when the setting is on and permissions granted; remind at start (0..60 s) and
  +5 min (5..6 min); no backlog after sleep; only an unpaused recording of that exact occurrence
  suppresses; 5 wording states; receipt key SHA-256(id + start), claimed before delivery; retry
  rejections 3 times, 15 s apart; <= 8 per poll; ledger 2 MiB, 10k receipts, 7 days.
- Port: adapt; `due` and wording pure in `core`; delivery on desktop.
- Hidden state: stage bitmask + attempts + retry_at in JSON. Use
  `reminder_deliveries(occurrence_key, stage, state {Claimed, Delivered, RetryWaiting, GaveUp}, attempts)`;
  derive recording state from Call.
- Size: 460/711, 2 ev. Tests: `reminder_tests.rs` 15, `reminder_state_tests.rs` 3.

## 8. Dictation (after phase 6, decision 2)

### 8.1 Hotkey decoder and event tap

- Source: `crates/dictation/src/hotkey.rs` 410 (`HOLD_MS=150` :29, `DOUBLE_PRESS_MS=350` :31,
  `input` :100), `mac/tap.rs` 198, `mac/globe.rs` 73.
- Mechanism: hold starts at 150 ms; two short presses within 350 ms lock; Escape cancels; extra keys
  cancel bare-key holds; autorepeat ignored; listen-only CGEventTap thread. Needs Input Monitoring.
- Port: lift decoder into `core`, tap into `desktop`. Size: 681/245, 2 ev. Tests: `tests/hotkey.rs`
  9.

### 8.2 Dictation session

- Source: `crates/dictation/src/machine.rs` 256 (`MIN_SPEECH_MS=300` :10,
  `MAX_LISTEN_MS=300_000` :12), `session.rs` 105, `audio.rs` 148; `E/dictation/*` 995.
- Mechanism: phases Idle, Listening, Transcribing, CleaningUp, Inserting, Error with a generation
  counter; < 300 ms voiced skips ASR; 16 kHz mic, -40 dBFS gate; streamed to the warm worker;
  optional cleanup with a 4 s cap and raw fallback; history saved before publish, 50 default.
- Port: lift machine; mic into `capture`; cleanup needs a warm runner (cold `claude -p` misses 4 s).
- Hidden state: outcome encoded in the next Idle message; use `DictationOutcome` column.
- Size: 2,235/1,280, 4 ev. Tests: `tests/machine.rs` 10, `session.rs` 6, `audio.rs` 6, engine 11.

### 8.3 Text insertion

- Source: `crates/dictation/src/insertion.rs` 362 (`RESTORE_MS=400` :36, `field_policy` :117),
  `mac/insertion.rs` 526.
- Mechanism: refuse secure fields and non-text AX roles; Chromium apps get Unicode key events (20
  UTF-16 units, 2 ms apart, 2..2,000 units); others: snapshot pasteboard (<= 128 items, 16 MiB),
  paste with Cmd+V, restore after 400 ms if unchanged; failure copies and says why.
- Port: lift into `desktop`. Size: 888/456, 2 ev. Tests: `tests/insertion.rs` 16.

### 8.4 Notch island overlay

- Source: `app/src-tauri/src/overlay.rs` 536 (`place` :152), `mac/panel.rs` 223 (non-activating
  NSPanel, joins full-screen Spaces); `app/src/screens/overlay.tsx` 637, `overlay-presence.ts` 156;
  CSS `app/src/index.css:3960-4727`. Island design studied from OpenAgentd (Apache-2.0).
- Port: drop with dictation for now. Keep `mac/panel.rs` as the recipe if the call prompt must float
  over full-screen apps without focus. Tests: `overlay.rs` 8, `panel.rs` 2, UI 12.

## 9. Desktop shell and React UI

Verdict: lift logic, restyle every visual. mrec's look (sift palette: slate, oatmeal, coral, sea,
chartreuse; Albert Sans + IBM Plex Mono; 14px root) conflicts with `docs/design.md` (one accent,
system font, transform/opacity motion with 120/200/320/400 ms tokens). UI totals: 23.6k prod lines
(CSS 4,727, gen 3,422, mock 2,452), 124 tests in 20 files; shell crate 3,395 lines, 31 Rust tests.
About 40 ev.

### 9.1 Design tokens

- Source: `app/src/index.css` (`@theme inline` :10, light :51, dark :113), `app/DESIGN.md` 403.
- Keep: semantic role names (ground, surface, subtle, ink, muted, line, control, focus, warning,
  danger, rec family), `@theme inline` indirection, `rec` separate from `danger`, six speaker
  colours (#386254 #7b5ea7 #a1662f #2f6f8f #8a4f6a #5d6b2f + dark variants), shadow float/pop,
  radius ladder 6/8/12/16 + pill. Change: one accent, system font, 16px root, lifefs motion tokens.
- Target: `packages/ui/tokens.css`. Hidden state: `data-native`, `data-window`, `data-preview` on
  `<html>` (`main.tsx:24-38`); use a `WindowKind` union. Size: 3 ev.

### 9.2 Primitives and shared components

- `components/ui/{button,controls,overlays}.tsx` 633 (Radix + cva; `Segmented<T>`, `Select<T>` take
  closed unions): lift into `packages/ui`, restyle via tokens, 1 ev.
- `components/page.tsx` 173 (Page, Section, Failure, Empty, ListSkeleton): lift.
- `lib/markdown.tsx` 441 + `markdown-view.tsx` 97 (block parser, citation refs, speaker resolution):
  lift logic; it renders lifefs derived-record citations. Tests `markdown.test.tsx` 6.
- `meeting-bits.tsx` 195 (`speakerColor` :96, avatars, rows): lift logic, restyle. `brand.tsx`:
  drop.

### 9.3 Shell, routing, Cmd+K palette, processing bar

- Source: `App.tsx` 368 (`MotionConfig reducedMotion="user"` :185), `main.tsx` 71 (QueryClient
  staleTime 10 s, memory-history router), `lib/routes.ts` 62 (10-name `Route` union),
  `shell/rail.tsx` 217 (Motion `layoutId="rail-selection"`), `shell/palette.tsx` 368 (cmdk in Radix
  Dialog), `shell/processing-bar.tsx` 115 (animates `height`).
- Port: adapt. Drive the palette from one command registry so it reaches every action; processing
  bar to transform/opacity; status from server Job rows. Sidebar mode in localStorage ->
  `SidebarMode` union.
- Size: 1,497/291, 3 ev. Tests: `App.test.tsx` 7, `processing-bar.test.tsx` 11,
  `processing-motion.test.tsx` 1.

### 9.4 Typed client and query hooks

- Source: `lib/engine.ts` 55 (`Transport` with `call`/`watch`), `lib/client.ts` 18 (mock when not in
  Tauri, `?scenario=`), `lib/tauri-transport.ts` 75 (64-event pre-id buffer), `lib/query.ts` 28,
  `lib/live.ts` 170, `lib/agenda.ts` 67.
- Port: adapt. Keep `Transport` shape and mock switch; data over HTTP via `packages/api-client`,
  streams via SSE, device state via Tauri commands. Size: 1,403/577, 2 ev.
- Tests: `engine.test.ts` 12, `tauri-transport.test.ts` 3, `agenda.test.ts` 10.

### 9.5 Generated ts-rs types

- Source: `app/src/gen` 153 files, 3,422 lines; `gen/methods.ts` 254 (78 methods).
- Port: drop. Generate `packages/api-client` from `openapi.json` (openapi-typescript +
  openapi-fetch) and a schemars-generated union for SSE event payloads.

### 9.6 Mock engine

- Source: `app/src/mock/engine.ts` 1,008 (`Handlers` mapped type over every method, so a missing
  handler fails typecheck), `fixtures.ts` 1,219 (fixed clock 2026-11-06 15:30), scenarios populated,
  empty, loading, error, pi-missing, recording.
- Port: keep the pattern, not the fixtures. Typed handler map over api-client operation ids, same
  `?scenario=` switch. 1 ev harness. Tests: `note-edits.test.ts` 3, `note-speakers.test.ts` 2.

### 9.7 Screens

| Screen | Source (prod/test lines) | RPC used | Verdict | Ev |
|---|---|---|---|---|
| Today | `screens/today.tsx` 766 + `today/attention-dismissals.ts` 54 / 656 | calendar.upcoming, meetings.*, permissions.*, speakers.assign | lift logic, restyle; attention items and dismissals from server (now localStorage) | 2.5 |
| Meetings list | `screens/meetings.tsx` 327 / 0 | meetings.list/search/transcript | lift logic; add `layoutId` list-to-detail | 1 |
| Meeting detail | `screens/meeting/*` 2,476 / 430 (player `Ribbon` :287, `Cite` note.tsx:25) | meetings.*, notes.*, speakers.assign/merge | lift logic, restyle; media URL becomes server HTTP Range | 5 |
| People | `screens/people.tsx` 518 / 0 | people.* | lift logic; add cross-source threads | 1.5 |
| Live + call prompt | `screens/live.tsx` 564, `floating.tsx` 149 / 152 | recording.*, detect.* | adapt to Call enum from desktop | 2.5 |
| Ask | `components/ask/*` 1,959 / 34 (pill to panel `layoutId="ask-surface"`) | ask.*, meetings.* | lift logic, restyle; runner picker replaces pi model | 4 |
| Settings + onboarding | `screens/settings/*` 2,643 + `onboarding.tsx` 444 / 498 | settings, permissions, models, calendar, agents | lift permissions rows, model rows, updater, notification test; drop pi, backups, dictation | 3 |
| Dictation + island | `screens/dictation.tsx` 247, `overlay.tsx` 637 / 12 tests | dictation.* | drop now | 0 |
Motion use is limited to the rail, Ask (every part calls `useReducedMotion`, fades 0.08 to 0.12 s)
and the processing bar. Tests: `today.test.tsx` 9, `today/attention.test.tsx` 8, `player.test.tsx` 4,
`speakers.test.tsx` 10, `note.test.tsx` 1, `floating.test.tsx` 3, `notification-test.test.tsx` 2.

### 9.8 Tauri shell: windows, tray, single instance, background start

- Source: `app/src-tauri/src/lib.rs` 135 (`launch` :35), `windows.rs` 302 (main 1280x800 min
  900x600; tray menu; `Launch::detect` :35 reads `--background` or AppleEvent `lgit` :144),
  `subscriptions.rs` 150, `host.rs` 267.
- Port: adapt into `desktop`. Tray becomes a webview popover. Keep single instance, hide on close,
  background start, navigation allowlist (`windows.rs:12`).
- Hidden state: `Launch.background`, `Lifetime.finished` AtomicBool, `TrayState`. Use `DesktopPhase`
  enum. Size: 1,109, 2 ev. Tests: `windows.rs` 2, `paths.rs` 2.

### 9.9 RPC bridge

- Source: `transport.rs` 259 (per-window streams, 32 per window, 4 MiB), `backend.rs` 109.
- Port: rewrite; keep a slim Tauri command set for device state with per-window stream ownership and
  cancel on close. Size: 368, 1 ev. Tests: 3.

### 9.10 Media protocol with Range

- Source: `app/src-tauri/src/media.rs` 334 (`parse` :19 strict
  `mrec-media://localhost/<uuid>/<audio|video>/<original|revision>`, `range` :80 single range or
  suffix, multi-range 416, 32 MiB body cap, stale revision 404).
- Port: adapt. Server serves uploaded media with tower-http Range; desktop protocol only for media
  still in the outbox. Keep the revision-pinning rule. Size: 1 ev. Tests: `media.rs` 4.

### 9.11 Notifications and updater

- Source: `notifications.rs` 155, `notifications/mac.rs` 362 (UNUserNotificationCenter delegate, 3 s
  submit timeout, click routes), `updater.rs` 291 (`Phase` :13, `can_install` :73 refuses while
  recording).
- Port: lift into `desktop`; fold `pending: Mutex<Option<Update>>` into `Ready(Update)`; recording
  check reads the Call enum. Size: 808, 2 ev. Tests: 10.

### 9.12 UI test harness and Playwright snapshots

- Vitest 4 + jsdom + Testing Library (`src/test-setup.ts` 30). `snapshots/render.ts`: every route x
  scenario x light/dark x 1280x800 and 900x600 into an HTML gallery; `interactions.ts` drives flows.
  No pixel diffs. Port the harness (1.5 ev) and add `toHaveScreenshot` baselines for the tray
  popover and 3 key screens.

### 9.13 Packaging and CI

- Source: `packaging/` (Python 899 lines: bundle, sign, release, cask, updater), `Info.plist`
  (LSUIElement + 4 usage strings), `entitlements.plist` (audio-input, calendars),
  `.github/workflows/check.yml` (macos-15). Self-signed identity, hardened runtime, not notarized,
  minisign `latest.json`, Homebrew cask.
- Port: adapt. Copy the plist keys and entitlements. Prefer Developer ID + notarization; self-signed
  works only for one machine. Size 2 ev. Tests: `packaging/tests/test_packaging.py` 14.

## 10. Totals

| Area | Prod LOC | Evenings |
|---|---|---|
| Contract, transport, storage, jobs, CLI, MCP, logging, backups, packaging | ~14k | 33 |
| Detection and capture | ~6.8k Rust+Swift | 26 |
| Local speech, Deepgram, speakers, people | ~13k | 30 |
| LLM runner, notes, Ask, calendar | ~6.5k | 31 |
| Dictation (deferred) | ~4.4k | 10 |
| UI and Tauri shell | ~27k incl. CSS and gen | 40 |
| Total | ~72k | ~170 (130 without dictation and island) |

## 11. Recommended port order

1. Licence clearance (decision 1). Every "lift" depends on it; a clean-room port changes estimates.
2. Phase 0: `packages/ui` tokens and primitives (9.1, 9.2) and the mock harness pattern (9.6).
   Cheap, and every later screen needs them.
3. Phase 1: `core` Job enum and queue (2.3), schema mapping (2.1), search (2.2), token scopes and
   the authorize table (1.1, 1.2), logging redaction (1.6), CLI table (6.9). The pipeline and all
   agent surfaces sit on these.
4. Minimal `AgentRunner` with the pi runner and login-env capture (6.1). Phase 3 notes need it, so
   it cannot wait for phase 9; claude-code and codex runners follow in phase 9.
5. Phase 2: Tauri shell, tray, single instance, updater, notifications (9.8, 9.11), typed client and
   palette (9.3, 9.4), permissions (3.10), media protocol (9.10). Capture needs the signed app host
   for TCC.
6. Phase 3: calendar links and matching as pure core (7.1, 7.2) with the Google reader; notes with
   citations, speaker refs, titles (6.2 to 6.4); export as projector (6.6); note corrections (6.5).
   These merge with meeting-capture's caption path.
7. Phase 4: detection and policy (3.1, 3.2), audio helper with crash safety (3.3, 3.4) after the
   `kill -9` spike against meeting-capture's helper, recording session and Call enum (3.5), silence
   watchdog (3.6), audio finalize (3.8), home layout (3.9). Ordered so detection is testable before
   capture.
8. Phase 5: model catalogue (4.1), ASR (4.2), worker (4.3), Deepgram (4.4), diarization (4.5, 4.6),
   alignment (5.1), people (5.5), voiceprints (5.2), echo reconciliation (4.7), playback (4.8),
   naming (5.3), merge (5.4). Each step consumes the previous one's output.
9. Phase 6: meeting detail, Today, people UI (9.7), Ask with tools as server MCP (6.7, 6.8), video
   capture and mux (3.7), retention (2.7), reminders (7.3). These read finished meetings.
10. Phase 8: MCP agent access off/read/control on the server (6.8); backups rewrite with pg_dump
    (2.6) in phase 10 when the server leaves the Mac.
11. Last, opt-in: self-voice isolation (4.9), then dictation (8.1 to 8.4) if kept. Isolation can
    suppress real speech, and dictation is not context gathering.
