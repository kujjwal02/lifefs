# Roadmap

The first goal is to retire meeting-capture and record every meeting with lifefs. Phases 0 to 4
port both predecessor apps and switch over. New sources and actions follow.

- `mc` is meeting-capture: `~/Documents/personal/meeting-capture`. Feature ids `F1` to `F28` refer
  to [port/meeting-capture-spec.md](port/meeting-capture-spec.md).
- `mrec` is `github.com/akaike-akshay-t/meeting-recording` at `e4a898c` (private, used with the
  owner's permission). Section numbers `m1.1` to `m9.13` refer to
  [port/mrec-spec.md](port/mrec-spec.md).
- Every port follows [port/method.md](port/method.md): pass 1 brings the code in, pass 2 refactors
  it to lifefs rules. Each pass runs in its own worktree. A 2-hour slot fits about 70% of features.
- Switch-over stages S0, S1, S5 and S6 refer to [port/cutover.md](port/cutover.md).
- Open choices are in [decisions.md](decisions.md). Port agents start only after the decisions
  they depend on are accepted.

Estimates are 2-hour slots. Six slots can run at once: three worktrees on the Mac and three on
`afk-agents`. Review sets the pace at 6 to 8 slots per day.

## Port and switch over

### Phase 0: foundations (serial, about 5 slots)

| Work | From | Slots |
|---|---|---|
| Workspace skeleton: root manifest with the union of both repos' workspace dependencies, lints, `clippy.toml`, file-size script, `just check`, lefthook, CI. One `cargo fetch` | new; lint set from mc and mrec | 1 |
| Port tooling: `tools/port/import_crate.py`, ast-grep rename codemod, handoff template | trial on 2026-11-18 | 0.5 |
| `packages/ui` design tokens and primitives, mock engine pattern | m9.1, m9.2, m9.6, restyled to [design.md](design.md) | 1 |
| Docs site: Fumadocs on React Router over `docs/`, built on Bun, published pages from an allow list, LikeC4 model of built code, `just docs` (local only), committed `wrangler.jsonc` checked by a dry run, `just arch-check` | new | 1 |
| Telemetry field registry and lint script | new, see [telemetry.md](telemetry.md) | 0.5 |
| `just dev`, dev ids, `just logs`, `just review`, handoff template | [live-testing-and-review.md](live-testing-and-review.md) | 1 |

Done when: `just check` passes on the Mac and on `afk-agents`. A 401-line `.rs` file, an `any`, a
missing model element and a GPL crate each fail it.

### Phase 1: spine (about 14.5 slots)

Status: built on branch `phase1`, not yet merged to `main`. All work rows are built, S0 is done
and S1 ran on a 10-meeting sample (decision 40). Live checks E2 to E13 pass on afk-agents. The
oracle's job-state stage reports 10 of 10 meetings equal; its parse stage reports "not built"
until the phase 2 parsers. Two correctness and security reviews ran; their open lows are in the
phase 1 handoffs.

| Work | From | Slots |
|---|---|---|
| `core`: ids, closed enums, transcript types, `Job` enum and `step` | mc F4 types, F3 (trial sketch), m2.3 | 2 |
| `telemetry` crate with registry, panic hook, recorder | mc F1, m1.6 | 1 |
| `store`: Postgres, sqlx, observations, jobs, transitions, leases, search | mc F3, m2.1, m2.2, m2.3 | 2 |
| `store` import tables: legacy meeting, STT reply cache, media index | [port/cutover.md](port/cutover.md) section 3 | 1 |
| Server skeleton: device tokens, scopes, `PUT /observations`, `/health`, OpenAPI, TS client | m1.1, m1.2, new | 2 |
| Settings as typed config; secrets table | mc F5, m1.5 | 1 |
| CLI: `lifefs jobs`, `debug timeline`, `agents check`, `search` and `GET /search` | mc F6, m6.9 | 1.5 |
| claude-code `AgentRunner` | mc F13 provider code, m6.1 | 1 |
| DB snapshots, `just mc-backup`; `lifefs retry`, `debug journey` | [live-testing-and-review.md](live-testing-and-review.md) | 1 |
| mc importer and parity oracle skeleton | [port/cutover.md](port/cutover.md) section 3, [port/method.md](port/method.md) oracle | 2 |

`debug replay` is built in phase 3 with the detectors. `reprocess` is built in phase 2 with
pipeline orchestration.

Switch-over: S0 (back up mc data and count it) and S1 on a sample (import twice; the second run
adds nothing).

Done when: `lifefs import mc --recent 10` matches the S0 counts for those meetings (lines per
type, payloads, job rows, STT caches, call folders), and a re-run adds 0 rows. The full import
runs at cutover (decision 40).

### Phase 2: meetings from captions (about 26 slots)

lifefs stands alone in phase 2. It never connects to meeting-capture and the two apps never run
at the same time. Old transcripts and notes are copied by hand later, not by a pipeline.

| Work | From | Slots |
|---|---|---|
| Core additions (wave 0): the `Call` enum and its pure `step`, new `SourceKind` and `JobKind` values | mc F10, decisions 33 and 34 | 1.5 |
| Phase 1 leftovers and docs (wave 0): a forward migration, `LegacyMeetingNotFound` moved to `store-import-mc`, these docs | phase 1 review | 0.5 |
| Meet and huddle parsers: observation bodies into `Transcript` | mc F4, decision 30 | 1.5 |
| Desktop shell: menu bar menu, Settings window, single instance, notifications, signed updater, SQLite outbox, Appearance setting | mc F26, m9.8, m9.9, m9.11 | 2 |
| Native messaging host | mc F8 | 1 |
| Meet extension in strict TypeScript with a React popup | mc F7 | 3 |
| Google OAuth, calendar events as observations, calendar match | mc F12, m7.1, m7.2 | 2 |
| Extraction with citations, quote check, repair turns | mc F13, m6.2 | 2 |
| Projector: render, section markers, hashes, atomic write to the notes folder | mc F14 | 1 |
| Meet intake and the `Call` book: rejoin, idle end, call stream and status | mc F9, F10 | 4 |
| Slack huddle captions | mc F11 | 1 |
| Dev inspector: lifecycles, transitions, event stream, retry and dump buttons | new | 2 |
| Pipeline orchestration, reprocess, merge, short-call rule | mc F15, m2.4 | 2 |
| End-to-end drivers: `just e2e meet`, `just e2e huddle` on patchrome | mc F28 | 2.5 |

Phase 2 builds no tool that reads mc data, logs or settings. The Google OAuth client is copied
into lifefs by hand once, for testing. The desktop app is a tray only: the popover is the main page
and Settings and the inspector open from it. The main window arrives in phase 4. The notes folder is
a setting that defaults to `~/Documents/lifefs/Meetings`. The app follows the system theme, with
Light and Dark pins in Settings.

Known gap: no route or CLI command sends Cancel in phase 2 (decision 53). The store's
cancel holds the meeting, but only SQL or a store call reaches it. The Cancel route and the
tray's Cancel arrive with the main window.

Proof: one week of real calls with mc quit. Zoom and Teams calls still use mc during that week,
with lifefs quit, because audio capture arrives in phase 3.

Done when, with the evidence each check needs:

| Check | Evidence |
|---|---|
| E1 Real calls give notes | Over the proof week, at least 5 Meet calls and 3 huddles each give one note within 5 min of the call's end |
| E2 Every quote checks out | Verdicts per note (exact, neighbour, fuzzy, moved). 0 failed after at most 2 repair turns |
| E3 Notes have lifefs's own format | Notes land in `notes.folder`, outside mc's notes folder, in the format lifefs defines; it need not match mc's (decision 101) |
| E4 No caption line is lost | Observations `<session_id>:<seq>` have no gaps. After `kill -9` of the server mid-call and a restart, the outbox drains and the count matches the extension's |
| E5 Rejoin and idle end | Rejoin within 10 min after a drop (tab crash, page unload, idle) gives one `Call`; after a leave, a tab close, Stop or window close it gives a new one (decision 55). 5 min with no line, heartbeats included, ends it. A server restart keeps open calls; they end by idle or Stop |
| E6 Huddle survives an app restart | One `Call` across the restart, with its source state read from the store |
| E7 Google OAuth on the server | The refresh token sits in the secrets table. Events arrive as observations. A revoked token moves the source to `NeedsAuth` and the tray shows it |
| E8 `lifefs reprocess <meeting>` | A second run reports 0 changes and writes 0 bytes |
| E9 Tray, single instance, notifications, updater | A second launch focuses the first. A note-written notification fires. The updater refuses to install while a call is live. A new notes folder gets the next note |
| E10 Dev inspector | Live `Call` and job transitions. Retry moves a failed job to `Queued`. Dump writes a bundle with no content in its logs |
| E11 Parsers on lifefs's own calls | Each test call parses into a `Transcript` whose line count equals the observation count |
| E12 `just check` green on the Mac and on `afk-agents` | LikeC4 elements, views and concept pages for each new crate, app and source. `/impeccable audit` passes on the tray, Settings, inspector and popup |
| E13 `just e2e meet` passes 3 runs in a row | A bot joins a test Meet, leaves and rejoins once. Observation count equals the extension's last seq, one note within 5 min, every scripted sentence in the transcript, 0 failed quotes, a reprocess writes 0 bytes |
| E14 `just e2e huddle` passes once | The same assertions for a huddle. If Slack blocks automation, huddles stay on the manual proof (E1) |
| E15 Light and dark themes | With Appearance on System, switching macOS to dark turns the tray, Settings, inspector and popup dark with no restart. Light and Dark pin the theme. Both pass WCAG AA in `/impeccable audit` |

Status: code-complete on branch `phase2`, not yet merged to `main`. `just check` passes on
`afk-agents`. E4 and E5 pass unattended in headless Chrome (`just live batch meet-chrome`, 132 s).
E12 and E15 pass a static `/impeccable audit` after the token fixes. Open: E1, E2 and E11 until
real calls after the switch; E6 after a restart (the huddle reader can go silent, see
`docs/tech-debt.md`); E7 needs the Google sign-in; E9's
updater needs a signed release; E13 and E14 need the test accounts. Deferred work is listed in
`docs/tech-debt.md`.

Dropped from phase 2: the shadow render of mc history (S2), the two-week shadow run on mc's live
logs and its log reader (S3), and the full mc import for the shadow render. The proof week
replaces them.

### Phase 3: call audio and transcripts, then switch (about 20 slots)

| Work | From | Slots |
|---|---|---|
| Capture helper spike: mc Rust helper vs mrec Swift helper on one call (decision 10) | mc F18, m3.3 | 1 |
| Two-stem capture helper, crash-safe WAVs, restart, mic recovery | mc F18 or m3.3, m3.4 | 5 |
| Mic-holder detection for huddles; per-app policy; prompt. Zoom and Teams are out of scope, as in mc | m3.1, m3.2 | 2 |
| Recording session: pause, resume, marks, silence watchdog | m3.5, m3.6 | 2 |
| Fault injection and capture detectors | mc F19, F2 | 2 |
| Deepgram fallback per failed 5-minute window | mc F16 | 2 |
| Local Parakeet and Whisper with Silero VAD, model installer, transcriber worker | m4.1, m4.2, m4.3 | 3 |
| Media deep links, `meetingcapture://` handler | mc F25 | 1 |
| macOS permissions, login item, first-run prompts | m3.10 | 1 |
| Call and host metrics | mc F27 | 1 |

Switch-over: S5 (the 9-step switch in a quiet hour, with a rollback per step). It runs once phase 3
is code-complete. mc and lifefs never run at the same time. Until then the installed dev app
(`just install-dev`) captures nothing: at the switch it registers the native host and the
`slack-huddle` source is resumed.

Done when: Meet and a huddle each give one lifefs note; a `kill -9` of the helper
leaves stems that play; mc is stopped and lifefs records every call.

Status: the code is merged to `main`. `just check` passes. Two live steps have run: the helper's
`record-segment` on the Mac and the `call-audio` kit scenario on the VM. The job host, the speech
models and the dev app on a real call have not run. Switch S5 has not started. Every done-when check
is open until those live steps run. Deferred work is listed in `docs/tech-debt.md`.

Decision 10 was settled as "port mc's Rust helper, no spike". Finalize moved to phase 4.

### Phase 4: meeting library, then retire mc (about 30 slots)

Status: the code is merged on branch `phase4` and compiles. Not done: lint (`just check`), the
`lifefs-review` skill, the impeccable audit, the migrations and the live run. No done-when check
has passed. [tech-debt.md](tech-debt.md) lists the deferred work.

| Work | From | Slots |
|---|---|---|
| Huddle window video, Meet tab video, finalize `call.mp4` | mc F20, F21, F22, m3.7, m3.8 | 6 |
| Retention purge, Drive archive and restore, backups | mc F23, F24, m2.6, m2.7 | 4 |
| Diarisation, voiceprints, speaker naming, merges, people | m4.5, m4.6, m5.1 to m5.5 | 7 |
| Echo reconciliation across stems | m4.7, mc F16 word drop | 2 |
| Meeting detail with synced transcript and player, library, Today, Cmd+K | m2.5, m9.3, m9.4, m9.7, m9.10, m7.2 | 6 |
| Ask over meetings; MCP server on `lifefs-server` | m6.7, m6.8 | 3 |
| Auto titles, note corrections, export, calendar reminders | m6.4, m6.5, m6.6, m7.3 | 2 |

Switch-over: S6. After a 3-week soak with mc stopped, copy `calls/`, archive mc data for 90 days,
and uninstall mc without `--zap`.

Done when: mc is uninstalled, every old deep link opens, and Ask answers "what did I commit to
this week" with cited lines.

### Phase 5: hardening (15 to 20 evenings)

Write the tests deferred from phases 0 to 4, using the test notes in both port specs and the
plan in [engineering-standards.md](engineering-standards.md). Add the telemetry canary check.

| Work | From | Slots |
|---|---|---|
| An index on `meetings(stream_key)`, which the lookup of an imported meeting by its call folder reads | imported media | 1 |
| Batch upload API: the outbox drainer sends many lines per request and the server stores them in one transaction, so a server far from its database or a long backlog drains in seconds | phase 2 live test (one line per request took 1.8 s over a 200 ms database link) | 2 |

### Later ports

| Work | From |
|---|---|
| Dictation: hotkey, session, insertion, notch overlay | m8.1 to m8.4 |
| Self-voice isolation | m4.9 |
| Capture fault injection: `inject.rs` with `LIFEFS_CAPTURE_INJECT`, `capture-check`, capture detectors and `debug replay` | mc F19, F2 |
| Transcriber worker protocol, so speech models run outside the `lifefs-jobs` process | m4.3 |
| Cancel and progress inside a speech window, so a hung model does not block the job host. Needs the transcriber worker | mrec |
| Window merge: LLM coherence check, language-check clips and the forced flag | phase 3 windows |
| Whisper and streaming ASR beside Parakeet | phase 3 |
| Call and host metrics | mc F27 |
| Recording marks and the live view | phase 3 |
| Media archive: FLAC step, hourly sweep and CLI commands | mc F24 |
| Playback audio muting for echo | mrec 4.8 |
| Today screen: calendar "Up next", dictation, record button, a clickable live call row | phase 4 window |
| In-app Google Drive sign-in: Settings starts the OAuth flow and stores the grant and its scopes, so a `needs_sign_in` grant needs no CLI command or secrets key file | decision 107 review |
| Google sign-in and revoke detectors: a detector on `google_sign_in.*`, `google_revoke.*` and `google_accounts.*` kinds, with the capture detectors | settings UX review G-14 |
| A `google-oauth` crate for the OAuth client, scopes, sign-in and revoke, used by the calendar source and `google-accounts`, so a Drive change no longer edits the calendar source | settings UX review G-25 |
| Ask streams tokens: Ask replies as Markdown or one JSON tool-call line with no schema, so text streams as it arrives; one runner session lives across the moves of one turn. Plan: [ask-streaming-plan.md](ask-streaming-plan.md) | phase 4 Ask |

Not ported: the Wispr Flow provider (mc F17, against Wispr's terms) and mrec's pi extension
(replaced by the MCP server).

## Context gathering beyond meetings

| # | Phase | Delivers | Done when |
|---|---|---|---|
| 6 | Messages and mail | Slack messages (Web API, user token), Gmail (history id), Outlook and Teams chat (Graph delta) | A week of mail and Slack ingests in under 10 min; a second run fetches only new items |
| 7 | Context layer | People, organisations, projects and threads across sources. Hybrid search (Postgres FTS + pgvector). Daily digest | "Everything about project X this week" returns meetings, mail and Slack in one view |
| 8 | Agent runners | codex and pi runners beside claude-code, plus an API runner. The API runner brings back the `anthropic` and `openai-compatible` choices on `PATCH /settings`, the `llm_api_key` route and `lifefs secrets set llm_api_key` | Each runner passes the same extraction run |
| 9 | Remote server | Linux VPS: TLS, backups, device enrolment and revocation | Desktop on two Macs reads the same data; a revoked device gets 401 |
| 10 | iOS | Voice notes, share sheet capture, search, meeting notes | A voice note on the phone shows on the Mac within 1 min |
| 11 | Windows | WASAPI capture, Windows tray | Phase 3 checks pass on a PC |
| 12 | Public release | Notarised builds, onboarding, OAuth verification, repo on GitHub, docs site on Cloudflare | A new user installs and records a call with no terminal step |

## Actions

| # | Phase | Delivers | Done when |
|---|---|---|---|
| A1 | Proposals | `actions` crate, capabilities, policy table, action lifecycle, dry run, audit log | A proposed Slack reply shows its exact payload and the observations behind it |
| A2 | Approved actions | Executors for Gmail draft, Slack post, calendar event, task create. Approval in the tray and on iOS | 20 approved actions run with no wrong recipient |
| A3 | Autonomous actions | Policy rows that allow named actions without approval, with rate limits and a kill switch | A week of autonomous follow-up drafts with zero sends outside policy |

## Development machines

- Mac (M2, 8 cores, 16 GB): desktop app, capture, extension, Swift and Tauri work, and the live
  server with its Postgres (`brew services` `postgresql@17`, database `lifefs_live`).
- `afk-agents` (Ubuntu 26.04, x86_64, 8 cores, 22 GB, docker, cargo, bun): test Postgres, the
  server, parsers, pipelines, the React UI, telemetry backend. Rsync source in; never rsync
  `target/`. It cannot build the macOS capture crates.
