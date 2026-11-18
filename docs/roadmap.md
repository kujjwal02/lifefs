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
- Switch-over stages S0 to S6 refer to [port/cutover.md](port/cutover.md).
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
| `store` import tables: legacy meeting, STT reply cache, media index, projection record, tombstone | [port/cutover.md](port/cutover.md) section 3 | 1 |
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

### Phase 2: meetings from captions (about 20 slots)

| Work | From | Slots |
|---|---|---|
| Desktop shell: tray, windows, single instance, notifications, updater, outbox | mc F26, m9.8, m9.9, m9.11 | 2 |
| Dev inspector: lifecycles, transitions, event stream, retry and dump buttons | new | 2 |
| Native messaging host | mc F8 | 1 |
| Meet extension in strict TypeScript | mc F7 | 3 |
| Meet intake and the `Call` enum; call stream and status | mc F9, F10 | 4 |
| Slack huddle captions | mc F11 | 1 |
| Google OAuth, calendar events as observations, calendar match | mc F12, m7.1, m7.2 | 2 |
| Extraction with citations, quote check, repair turns | mc F13, m6.2 | 2 |
| Projector: render, section markers, hashes, atomic vault write | mc F14 | 1 |
| Pipeline orchestration, reprocess, merge | mc F15, m2.4 | 2 |

Switch-over: S2 (shadow render of all imported meetings into `~/lifefs-shadow`) and S3 (lifefs
tails mc's live logs read-only for 2 weeks).

Done when: 111 unedited mc notes render byte-identical, 26 edited notes keep every edit, and two
weeks of live calls give one matching shadow note per mc note.

### Phase 3: call audio and transcripts, then switch (about 20 slots)

| Work | From | Slots |
|---|---|---|
| Capture helper spike: mc Rust helper vs mrec Swift helper on one call (decision 10) | mc F18, m3.3 | 1 |
| Two-stem capture helper, crash-safe WAVs, restart, mic recovery | mc F18 or m3.3, m3.4 | 5 |
| Mic-holder detection for Zoom, Teams, huddles, FaceTime, Webex; per-app policy; prompt | m3.1, m3.2 | 2 |
| Recording session: pause, resume, marks, silence watchdog | m3.5, m3.6 | 2 |
| Fault injection and capture detectors | mc F19, F2 | 2 |
| Deepgram fallback per failed 5-minute window | mc F16 | 2 |
| Local Parakeet and Whisper with Silero VAD, model installer, transcriber worker | m4.1, m4.2, m4.3 | 3 |
| Media deep links, `meetingcapture://` handler | mc F25 | 1 |
| macOS permissions, login item, first-run prompts | m3.10 | 1 |
| Call and host metrics | mc F27 | 1 |

Switch-over: S4 (lifefs capture beside mc, no shared extension profile), then S5 (the 9-step
switch in a quiet hour, with a rollback per step).

Done when: Teams, Zoom, Meet and a huddle each give one lifefs note; a `kill -9` of the helper
leaves stems that play; mc is stopped and lifefs records every call.

### Phase 4: meeting library, then retire mc (about 30 slots)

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

### Later ports

| Work | From |
|---|---|
| Dictation: hotkey, session, insertion, notch overlay | m8.1 to m8.4 |
| Self-voice isolation | m4.9 |
| Meet end-to-end driver | mc F28 |

Not ported: the Wispr Flow provider (mc F17, against Wispr's terms) and mrec's pi extension
(replaced by the MCP server).

## Context gathering beyond meetings

| # | Phase | Delivers | Done when |
|---|---|---|---|
| 6 | Messages and mail | Slack messages (Web API, user token), Gmail (history id), Outlook and Teams chat (Graph delta) | A week of mail and Slack ingests in under 10 min; a second run fetches only new items |
| 7 | Context layer | People, organisations, projects and threads across sources. Hybrid search (Postgres FTS + pgvector). Daily digest | "Everything about project X this week" returns meetings, mail and Slack in one view |
| 8 | Agent runners | codex and pi runners beside claude-code, plus an API runner | Each runner passes the same extraction run |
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

- Mac (M2, 8 cores, 16 GB): desktop app, capture, extension, Swift and Tauri work.
- `afk-agents` (Ubuntu 26.04, x86_64, 8 cores, 22 GB, docker, cargo, bun): Postgres, the server,
  parsers, pipelines, the React UI, telemetry backend. Rsync source in; never rsync `target/`.
  It cannot build the macOS capture crates.
