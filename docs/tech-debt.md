# Tech debt

Work deferred to keep the happy path moving. Each row names what is missing, what fails today
and where it was found. The hardening phase works through this list. Plans stay in `docs/` and
are not published.

| Area | Deferred work | What happens today | Found in |
|---|---|---|---|
| Pause | Raw page frames (`frame_failed`, `telemetry_frames`, `page_snapshot`) still reach the host while paused; the host stores none | The worker relays them, the host drops them | Review round 10, I1 low 5 |
| Pause | A Meet chat with no sent time falls back to "paused now", so a chat replayed after a reload is judged by arrival time | Possible stored chat from a pause if Meet omits the time | Review round 10, M9 |
| Pause | The outbox "told the server" flag on a pause switch changes in place, with no transition table | Works; the state is not an explicit lifecycle | r10-pause self-review |
| Pause | A huddle row said just before a pause change and not yet read is dropped | Up to one row lost at a pause edge | r10-pause self-review |
| Calls | An outage backlog can merge two back-to-back meetings with the same code when the next one starts before the last one's end reached the server | One call holds both meetings | Review round 10, M5 |
| Calls | The idle limit has no lower bound tied to the 60 s heartbeat; it needs a decision: a floor of 3 heartbeats, or a drill exemption | An idle limit under two heartbeats ends live calls idle; the drill runs 30 s | Review round 10, I2 low 8 |
| Calls | Settle an idle end only to an end at or after the newest line of every session with no end, with no window | `settle_idle_end` accepts ends up to two heartbeats before the last line, so a sibling that outlived a `left` by under 120 s and then died yields `left` | r10-end self-review, High |
| Calls | After a deliberate end, a line from a session with no stored end opens a new call | Its speech goes to the record only; Meet's reconnect overlay stops heartbeats, so the two-heartbeat rule can judge the session dead | r10-end self-review, High |
| Calls | One closed session state that holds the end | `add_line` reattaches a session without clearing `end_reason`, so stale ends feed the settle | r10-end self-review, Medium |
| Calls | End an idle call at `last_heard_at`, not at sweep time | A late sweep moves `ended_at` and with it the rejoin and settle windows | r10-end self-review, Medium |
| Calls | Take the heartbeat cadence from one constant through codegen | `SESSION_HEARTBEAT_MS` copies the tab and huddle cadence by hand | r10-end self-review, Medium |
| Calls | Trace a refused settle with the call id and the rejection | A refused settle leaves no log and no transition row | r10-end self-review, Medium |
| Calls | Reword the store doc of the call's session to "the session linked to the call last" | The doc says "newest line", but the query orders by link id; `CallView.session_id` is right | Review round 10, D-L8; r8-kit |
| Titles | Find why `late-title`'s `titled` PUTs after `call_ended left` never set `calls.title` | M14 is coded and `just check` is green, but the live scenario fails: the title stays NULL for 30 s | r10-title |
| Pipeline | The deploy parse probe runs inside the deploy transaction, and its panic is not caught | A slow or panicking probe holds the deploy | Review round 9, low 6; round 10, D-L5 |
| Pipeline | Make `unreadable_count` take the input observations and reuse the transcribe step's parser selection | The probe picks the parser from the first observation and skips the mixed-kinds check; no effect while inputs are uniform | Review round 10, D-L4 (unverified) |
| Tooling | `just check` does not flag unused `.sqlx` query files; two exist (`622d18a9`, `cecd7e01`) | Stale cache files stay in the repo | Review round 10 |
| Tooling | Popup Stop and its 5 min resume window have no unattended live check | Covered only by a manual run | E5 headless run |
| Tooling | `just live` does not handle `CARGO_BUILD_TARGET`, and its use of `jq` is not documented | The recipe names both in its error, with no change to the lookup | r9-deploy; review round 10, low 8 row |
| Tooling | Run a full `lifefs-review` self-review on r10-title | Covered by `just check` and the design review only | r10-title |
| Tooling | Run `/impeccable audit` on the tray uploads notice and the sources pane empty state | Neither changed screen has an audit | Review round 10, section 5; r10-pause |
| Tooling | Record live evidence for the r9-ext (1 to 8), r9-host (1 to 4) and r9-deploy (1 to 3) live steps | No evidence recorded in the round 10 range | Review round 10, section 5 (unverified) |
| Extension | End a session lost across a Chrome restart at its last event time | The session ends `page_unload` at the Chrome start time | Review round 10, I2 low 4 |
| Extension | Clear a Leave press when the host dialog closes with the controls still shown (Cancel, Escape) | Cancel, no click, then a drop ends `left` (final) and splits the meeting | Review round 10, I2 low 2; r10-end self-review, High |
| Extension | End an expired Stop `user_stopped` at `stoppedAtMs + RESUME_WINDOW_MS` in `session-recording.ts` | An expired Stop ends at the Resume time | Review round 10, I2 low 11 |
| Extension | End an `unloading` page whose controls went at the vanish time | The worker ends `tab_closed` at removal, up to 5 min late | r10-end self-review, Medium |
| Extension | Map an `unloading` page to `away unloaded` on disconnect, and give `unloading` a due time | A later close reads as a crash; a missed disconnect leaves the session attached | r10-end self-review, Medium |
| Extension | Make the rejection reason a closed enum in `HostMessage::Rejected` (`paused` or `invalid`) | The worker parses the string `"paused"` at entry | r10-title |
| Extension | Log `paused` refusals at debug and keep the `event_rejected` fault for other reasons | Every call that starts while paused logs `console.error` and records a fault for its refused `titled` | Review round 10, D-L1 |
| Huddle | Store the stopped huddle id with the reader cursor | A tray Stop of a huddle is held only in memory and is lost on restart | Review round 10, I2 low 12 |
| Huddle | Check whether Slack reuses one huddle window for another channel | If it does, the new huddle's lines join the old call under the old title | Review round 10, I3 low 10 (unverified) |
| Huddle | Match a resume cursor whose hash came from a `health` line | Such a cursor never matches; the reader resends rows after captions pass, at the cost of duplicate uploads | r10-title |
| Huddle | Gate the `started` line on the reader's capture, which includes the user's Stop | The second gate checks only the pause, so a `started` with names built just before a tray Stop uploads its names | Review round 10, D-L9 (unverified) |
| Huddle | Make `KeyUnreadable` absorbing and retry the secret load on the status poll or a tray action | `PermissionMissing` can leave `KeyUnreadable`; a fixed secret file needs a restart | Review round 10, D-L2 |
| Huddle | Clean up damaged secret aside files and keep a second same-second aside | Aside files are never removed; a second rename in the same second replaces the earlier aside | Review round 10, D-L3 (unverified) |
| Git history | Round 7 commit `3cf573d` has no body with its root cause | History lacks the reason | Review round 8, low 10 |
| Huddle | The desktop adapter parses `<huddle id>:<seq>` itself instead of through `HuddleId` | Two copies of one format; the proof crate never ran the real parser | Review e6-fix, M |
| Huddle | An old-format cursor no longer parses, so a huddle open across the upgrade starts a new call | One huddle splits into two calls; the old one ends by idle after 5 min; no line lost | Review e6-fix, M |
| Huddle | The resume reads the whole outbox: no index on `(source, stream_key)`, sent rows never deleted | Resume slows as the outbox grows | Review e6-fix, L |
| Outbox | `ON CONFLICT DO NOTHING` still drops a new line silently when the outbox is unreadable at resume or a late Meet event reuses a pruned session's seq | The line is lost with no error | Review e6-fix, M |
| Huddle | Find why the caption reader goes silent after an app restart, then fix it. Run one silent E6 restart with `lifefs_huddle_captions=debug` and read `huddle.list_matches_cache` and `huddle.busy_reads` | After a restart Slack's caption list can stop changing while the app reports healthy, so the rest of the huddle is not recorded. E6 is not proven after a restart | E6 final run, review e6-fix H |
| Huddle | The busy-read limit takes 20 s, not the stated 10 s, and health is never judged when all of Slack answers busy. Set `is_list_answering` to `busy_reads == 0` and let the settle timer do the timing | A fully busy Slack window can stay healthy and silent | Review e6-fix, section 18 |
| Capture lints | Run clippy on the capture crates under the workspace deny lints (`print_stdout`, `expect_used`, `indexing_slicing`, `unwrap_used`); permissions also needs `let_underscore_must_use` and `indexing_slicing` in `mac.rs` fixed | Only `cargo check` passes; `just check` fails on these crates | Phase 3 capture handoff; Phase 3 permissions handoff |
| Capture tests | Run the lifted unit tests in stem-timing, stem-writer, capture-protocol, capture-audio, the helper and permissions (9 tests in `src/tests.rs`) | The tests are in the tree and have never run in this workspace | Phase 3 capture handoff; Phase 3 permissions handoff |
| Capture log fields | Register the helper's log keys (`hal.*`, `capture.*`, `device.*`, `recorder.line_count`, `permission.*`) in the telemetry registry | The field policy drops unregistered keys, so helper log lines lose most fields | Phase 3 capture handoff |
| Capture fault injection | Lift `inject.rs` with `LIFEFS_CAPTURE_INJECT` and `capture-check`; build capture detectors and `debug replay` (F19, F2) | Capture faults show only in logs; the debug-only hooks in capture-audio (`inject_hal_changes`, `inject_powered_on`, `probe_device_list_listener`, tap `*_for_test`) have no caller | Phase 3 capture handoff; owner cut |
| Video | Lift `video-capture`, `video.rs`, `VideoCommand`, `VideoReport`, `windows` and `request-screen-recording` (F20, F21) | Audio only; `PermissionService::ScreenRecording` and `capture::request_screen_recording` have no caller | Phase 3 capture handoff |
| Finalize and purge | Build `call.mp4`, `finalize`, `pending-finalize`, `purge-media` and `delete-finalized-fragments`; finalize moved to phase 4 | D1 keeps stems as WAV segments; no `call.mp4` | Phase 3 capture handoff |
| Capture repair | Restore the "archived folder" check in `repair_folder` if a Drive archive is built | `repair_folder` repairs every folder whose lock is free | Phase 3 capture handoff |
| Capture segments | Store the segment number and state in the desktop DB (F18 item 5) | `next_segment_number` reads `audio.json` and `NNN-` stem files only | Phase 3 capture handoff |
| Capture telemetry | Add a dump reason for an app request | Helper dumps are headed `debug_report` | Phase 3 capture handoff |
| Capture comments | Remove mentions of video and finalize in stem-writer and stem-timing doc comments | The comments name processes lifefs does not have | Phase 3 capture handoff |
| Capture file size | Split `record.rs` (about 1,480 lines) and `track.rs` (1,077 lines) under the file cap | Both exceed the cap | Phase 3 capture handoff |
| Capture proof | Prove AirPods mid-call, sleep mid-call and CPU under 5%, which mc never proved | Unproven | Phase 3 capture handoff |
| Core API | Move `PurgeRecord`, `CallMedia::scan` and `stem_of` into a crate that may do IO | The app cannot list a call folder's stems or read a purge record | Phase 3 core handoff |
| Core settings | Decide if call audio gets its own pause switch | Capture has no switch; it follows the Meet or huddle pause | Phase 3 core handoff |
| Core tests | Unit tests for `CallKey::parse`, `external_id` and `MediaLink` round trips | No test covers them | Phase 3 core handoff |
| Docs and architecture | LikeC4 elements, views and concept pages for `call-audio`, capture, capture-supervisor, permissions, stt, stt-local, desktop-jobs, the window merge, the Deepgram proxy, call audio intake and the desktop panes; run `just arch-check` | None written; `call-audio` has one element with one relation to `core` | Phase 3 core, capture, desktop, intake, jobs, permissions, stt-local, windows handoffs |
| Desktop bundle | Ship `lifefs-capture` and `lifefs-jobs` in the `.app` (Tauri `externalBin`), signed | The helpers are found next to the executable or through `LIFEFS_BIN_DIR`; a bundled app without them logs `capture.helper_missing` and records no audio | Phase 3 desktop handoff; owner cut |
| Desktop bindings | Regenerate `src/gen/bindings.ts` with `write-bindings` | The bindings for the Permissions and Speech model panes (four commands and their types) are hand-written; `just check` may show a diff | Phase 3 desktop handoff; owner cut |
| Desktop media links | Register the `lifefs://` and `meetingcapture://` schemes for a dev build | Links open only in a bundled app; `tauri dev` has no `Info.plist` | Phase 3 desktop handoff |
| Desktop UI | Add a Settings progress bar for the model download; notify on `BothStemsSilent` | The pane shows the text "x of y MB"; no notification | Phase 3 desktop handoff |
| Capture driver | Retry a refused start or resume | A call whose start fails has captions only until it ends | Phase 3 desktop handoff |
| Capture driver | Queue a job for audio recorded before a restart of the app | The folder of the first app run gets no job; only folders stopped in this run are queued | Phase 3 desktop handoff |
| Meet calls | End a call from the server's view | A tab that dies with no `call_ended` records for up to 180 s more | Phase 3 desktop handoff |
| Job host | Kill the host when the app crashes | A crash leaves `lifefs-jobs` running; the next app start spawns a second one | Phase 3 desktop handoff |
| Outbox | Review `Outbox::tail`, added to a shared crate from a feature branch | It reads under a write transaction every 500 ms | Phase 3 desktop handoff |
| Desktop lints | Run clippy, check file caps (`capture.rs` is 354 lines) and run `/impeccable audit` on the Permissions and Speech model panes | None run | Phase 3 desktop handoff |
| Call audio ids | Put the capture id in `external_id` (core) | A reused call key loses the later call's speech with a 409 | Phase 3 intake handoff |
| Call audio intake | Withhold audio lines whose time falls in a source pause (decision 54's second check) | The server stores every audio line; only the capture side gates a pause | Phase 3 intake handoff |
| Call audio store | Use `sqlx::query!` with prepared `.sqlx` data | Six queries use runtime `sqlx::query` and are unchecked at compile time | Phase 3 intake handoff; owner cut |
| Call audio store | Read lines by time range | Each read parses every audio line of the call key | Phase 3 intake handoff |
| Call audio store | Handle a hung desktop job | A call with no `transcripts_complete` keeps captions; partial windows merge on any later rerun | Phase 3 intake handoff |
| Meeting input | Record audio observation ids on the revision | A revision lists Meet or huddle ids only | Phase 3 intake handoff |
| Ownership rule | Handle clock skew over 30 s between capture and the call's first line | The line joins the previous call of the key, or none | Phase 3 intake handoff |
| desktop-jobs | Trim silence over 1 s before a Deepgram request (mc's cut code read finalized stems, which D1 removed) | The whole 5-minute window is sent and billed | Phase 3 jobs handoff |
| desktop-jobs | Run `stem_writer::repair_folder` before reading a folder | A segment whose helper was killed is sized by file length; a stale WAV header can shorten what is read | Phase 3 jobs handoff |
| desktop-jobs | Add `telemetry::Service::Jobs`, init telemetry in `lifefs-jobs` and register job id, call key and window count | No log file; the bin's `tracing` events go nowhere and a fatal error prints to stderr | Phase 3 jobs handoff |
| desktop-jobs | Guard two hosts on one queue file | The second host requeues the first host's running job; both run it; the outbox keeps one copy of each line | Phase 3 jobs handoff |
| desktop-jobs | Requeue a `Failed` job; add a job list for the UI | `Refused` and `Local` failures stay failed; `state_of(folder)` is the only reader | Phase 3 jobs handoff |
| desktop-jobs | Show a model-not-installed job in the UI | The job waits with no notice | Phase 3 jobs handoff |
| desktop-jobs | Reload a rotated device token | The host reads the token file once at start | Phase 3 jobs handoff |
| desktop-jobs | Handle a folder with no stem audio, or a stem with no `started_at` | The job fails as `Local` with no `TranscriptsComplete`; the stem's windows are skipped | Phase 3 jobs handoff |
| desktop-jobs | Delete `stt/` replies after the lines are sent | Reply files stay in the call folder | Phase 3 jobs handoff |
| desktop-jobs | Tests for `step`, window numbering and resume; lints and file caps | None | Phase 3 jobs handoff |
| Permissions | Add a probe mode that opens only the tap | The system-audio request opens the mic for 1 s too, so the mic prompt can show first; the 1 s WAV files go to a 0700 temp folder deleted on return | Phase 3 permissions handoff |
| Permissions | Judge the probe by the privacy record | A tap that opens but stays silent reads Granted from the probe; the next `status` reads the real record | Phase 3 permissions handoff |
| stt-local install | Add model delete and offline install from a cached archive | A model can only be added, by download | Phase 3 stt-local handoff |
| stt-local install | Lift mrec's 15 tests and add tests for `step` | Only `cargo check` gates the crate | Phase 3 stt-local handoff |
| stt-local speech | Cancel and progress inside a window (mrec had both) | A window runs to its end; a hung model blocks the job host | Phase 3 stt-local handoff |
| stt-local speech | Language choice: v3 covers 25 European languages, no Hindi | Hindi speech gives poor or empty text; only an empty window falls to Deepgram | Phase 3 stt-local handoff |
| stt-local speech | Handle a reply with text but no word timings | That utterance adds no `TimedWord` | Phase 3 stt-local handoff |
| stt-local speech | Lift mrec's `asr/audio.rs` (WAV read and resample) | The caller passes 16 kHz mono `i16` samples | Phase 3 stt-local handoff |
| stt-local install | Store model install state in a `model_installs` SQLite table | The state is one file per model, `<dir>/.<id>.state.json` | Phase 3 stt-local handoff |
| stt-local build | Check the Mac link of sherpa-onnx | The first Mac build may fail at link | Phase 3 stt-local handoff |
| stt | Split the 401 from the server (device token) and the 401 from Deepgram (key) | Both read `KeyRefused`; the text names both causes | Phase 3 stt handoff |
| stt | Use one `DeviceToken` type with the desktop app | `DeviceToken` is a second type; the job host reads the token file and wraps the text itself | Phase 3 stt handoff |
| stt | Make `ProviderKind` and `core::SttProvider` one type | The caller maps one to the other | Phase 3 stt handoff |
| stt | Port mc's Opus round trip and cache key tests; add a reply cache store | No tests; `ReplyCacheKey` only and the job host owns the files | Phase 3 stt handoff |
| stt | Pin `ProviderKind::default_model` for Parakeet to the build | The label is `parakeet`, so labels read `parakeet/<model the caller passes>` | Phase 3 stt handoff |
| Capture restart | Add mc's 30 s and 5 min retries after repeated failures, and mrec's 60 s system-audio warning | The fourth failure within 60 s moves to `Failed`; capture stays off until `stop` | Phase 3 supervisor handoff |
| Capture restart | Resume the same folder after an app restart mid-call | A new `start` makes a second folder for the call | Phase 3 supervisor handoff |
| Capture supervisor | Check the spawn bound of 30 s and sleep-entry bound of 60 s, which are new constants and not from mc | A helper with no sample for 30 s is killed and restarted | Phase 3 supervisor handoff |
| Capture supervisor | Route helper permission reports to the Permissions pane | `Permission`, `MicUnavailable`, `Gap` and `StreamLost` lines are dropped | Phase 3 supervisor handoff |
| Capture supervisor | Retry an outbox line that failed to store | The failure is logged; the line is lost | Phase 3 supervisor handoff |
| Capture supervisor | Repair old call folders at app launch; port `DumpRecorder`, `SetDebug`, permission state | A folder left by an app crash keeps a wrong WAV header until a job repairs it; repair runs only after the supervisor kills a helper | Phase 3 supervisor handoff |
| Silence watchdog | Add the 60 s system-audio warning and a reset on `keep_going` | Only the 5-minute both-stems report exists | Phase 3 supervisor handoff |
| Capture telemetry | Add `capture_protocol::report_lines::log_audio_report` and the call key on log lines | Lines carry lifecycle names, error kind, pid and delay only | Phase 3 supervisor handoff |
| Segments table | Replace the `SegmentEnd` rules in SQL `WHERE` clauses with a `step` function | Final states are never overwritten | Phase 3 supervisor handoff |
| Capture supervisor tests | Step tests, backoff tests, the two mrec silence tests and clippy pedantic | None run | Phase 3 supervisor handoff |
| Window merge | Take speech minutes from a voice detector, as in mc | Speech minutes are the time the speech words cover, with pauses under 1 s counted | Phase 3 windows handoff |
| Window merge | Meet caption-refusal check (`Failed` for Meet); it reads the raw call log | A Meet call with refused captions falls back only through the empty, too-few or sparse checks | Phase 3 windows handoff |
| Window merge | LLM coherence check, language-check clips and the forced flag | Garbled Latin-script captions with normal word density stay | Phase 3 windows handoff; owner cut |
| Window merge | Speaker turns for remote speech (`TimedWord` needs a speaker number) | Two remote speakers with no pause between them share one line and one name | Phase 3 windows handoff |
| Window merge | Registry fields and a log line for `MergeCounts` | The counts are computed and dropped | Phase 3 windows handoff |
| Window merge | Tests F16 lists: `decide`, speaker naming, echo drop; clippy pass (`indexing_slicing` in lifted code, casts) | No tests; clippy not run | Phase 3 windows handoff |
| Deepgram proxy | Name a secret slot for Deepgram | The route reads `transcription_api_key` | Phase 3 windows handoff |
| Deepgram proxy | Add a rate limit and a per-device byte budget | Any device token can spend the key without limit | Phase 3 windows handoff |
| Deepgram proxy | Register log fields (bytes, status, duration) | The route logs nothing | Phase 3 windows handoff |
| API schema | Run `just openapi` to regenerate `openapi.json` and `schema.d.ts` (core and windows edited them by hand; the Deepgram route is missing) | Both files are hand-edited; `diff-openapi` may report a format difference | Phase 3 core handoff; Phase 3 windows handoff; owner cut |
| Meeting calls | Detect the mic holder and prompt for Teams, Zoom, FaceTime and Webex calls | Only Meet calls and huddles record audio | Phase 3 owner cut |
| Transcriber worker | Build the transcriber worker protocol (m4.3) | Speech models run inside the `lifefs-jobs` process | Phase 3 owner cut |
| Speech models | Add Whisper and streaming ASR | Parakeet is the one local model | Phase 3 owner cut |
| Metrics | Build call and host metrics (F27) | No samplers | Phase 3 owner cut |
| Recording | Build marks and the live view | Neither exists | Phase 3 owner cut |
| Tooling | Run `just check` on phase 3 | Only `cargo check` ran per crate; clippy, file-size caps, docs pages and LikeC4 elements for the new crates are missing | Phase 3 owner cut |
| Call audio | Carry the source kind in the call-audio line | A Meet code equal to a huddle id shares lines | Phase 3 server review |
| Call audio | Bound a call's lines by the capture span | A line more than 30 s after the call's recorded end waits with no owner, and that call gets no speech rerun | Phase 3 server review |
| Call audio | Withhold a call-audio line whose time falls in a pause of its source; refuse `call-audio` in the pause and resume routes | The server stores every uploaded window; only the desktop pause keeps paused audio out | Phase 3 server review |
| Call audio | Take the call book lock only for `transcripts_complete` | Every audio line takes the global lock | Phase 3 server review |
| Capture | Recover non-final segment rows in `Supervisor::new` | App death leaves `capture_started` with no `capture_ended`; the rows stay open | Phase 3 capture review |
| Capture | Add an `Asleep` state to `CaptureProcess` | A wake can send two `Start` commands; dark wakes can trip the 60 s limit | Phase 3 capture review |
| Capture | Move the paused-pause rule and the helper slot into `step` | Two rules sit outside the transition table | Phase 3 capture review |
| Capture | Keep the call key until the call thread confirms a stop | After `NoAnswer` on stop, a second thread can run for the same key | Phase 3 capture review |
| Capture | End segment rows on `Slept` | Only line order closes them | Phase 3 capture review |
| Capture | Keep a capture alive across a pause that times out | The desktop stops the capture after any pause error; a resume starts a new folder | Phase 3 capture review |
| Desktop | Skip the 180 s silence rule for a stopped or paused Meet session | Heartbeats every 60 s keep the session; if they stop, the call ends and a resume is ignored | Phase 3 desktop review |
| Desktop | Find a call that started more than 4 hours before an app restart | The call has no audio after the restart | Phase 3 desktop review |
| Desktop | Hold capture on an unparsed or unknown Meet row | The stop is missed and audio continues | Phase 3 desktop review |
| Desktop | Stop calls off the main thread at quit, and enqueue their jobs at quit | Quit blocks up to 12 s per call; the job is queued at the next app start | Phase 3 desktop review |
| Desktop | Hold when any session of a call key is stopped | A second tab or a rejoin resumes audio while the first tab is stopped | Phase 3 desktop review |
| Desktop | Repair a lagged capture report channel at once | A lost `Stopped` report gets its job at the next app start | Phase 3 desktop review |
| Desktop | Add a requeue button for a failed transcription job | Nothing calls `DesktopJobQueue::requeue_failed` | Phase 3 speech review |
| Job host | Tell an app quit from a host crash | Three interrupted runs fail the job | Phase 3 speech review |
| Job host | Keep the retry count across a host restart | A restart resets attempts to 1 | Phase 3 speech review |
| Job host | Tell Deepgram's 409 from the server's 409 | Every 409 waits 600 s per run with no limit | Phase 3 speech review |
| Telemetry | Register `job_id` | Two warnings log it unregistered | Phase 3 speech review |
| Window merge | Carry the window's audio length in `TranscriptWindow` | A span ends at the last speech word; later captions in the window stay, even where speech-to-text heard silence | Phase 3 speech review |
| Window merge | Shift the caption-only path to the capture start | A call that keeps all captions starts at the first caption event | Phase 3 speech review |
| Window merge | Break speech lines on a speaker change | Two remote speakers with no 0.8 s pause share a line and a name | Phase 3 speech review |
| Live run | Install the speech models and run `lifefs-jobs` on a recorded call folder | The installer downloaded 333 of 488 MB and stopped; Parakeet, the Deepgram fallback and the job host's outbox lines have never run | Phase 3 live run |
| Live run | Run the dev app on a real Meet call and a huddle: capture start, pause, resume, kill of the helper, job queue | Only the helper's `record-segment` and the server's `call-audio` kit scenario have run | Phase 3 live run |
| Tooling | Add a command that installs the speech models without the Settings pane | Only the Settings pane calls the installer | Phase 3 live run |
| Tooling | Start the server, the desktop app and the extension from `just dev`, and write the dev native host manifest | `just dev` starts Postgres only | Phase 3 live run |
| Licences | Confirm the `bzip2-1.0.6` entry in `deny.toml` | The integrator added it for `libbz2-rs-sys`, which the sherpa-onnx build script pulls in | Phase 3 checks |
| Telemetry | Decide whether `device.uid` stays a local-only log key | A USB device UID can hold a product name; the key is registered as local text | Phase 3 checks |
| Tooling | Bring 15 functions under the clippy cognitive-complexity limit of 15: 13 in `crates/capture/src` (`audio.rs`, `record.rs`, `record/device_follow.rs`, `record/silence.rs`, `probe.rs`, `devices.rs`, `devices/delivered_rate.rs`, `audio/segment_observer.rs`, `app_requests.rs`) and 2 in `apps/desktop/src-tauri/src/capture/` (`reports.rs`, `stopped_folders.rs`) | `just check` fails in `check-rust` at clippy on the Mac; every other step passes | Phase 3 checks |
