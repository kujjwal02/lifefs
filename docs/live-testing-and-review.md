# Live testing and review

Until the hardening phase, lifefs is checked by live runs on real data and by code review. These
are the tools for both. Each lands in the phase named, before the features that need it.

## Live testing

### One command to run everything (phase 0)

- `just dev` runs the dev stack under process-compose (`process-compose.yaml`, decision 81), in
  its terminal UI. Each process waits for the one before it to pass its readiness check:
  1. `postgres`: Postgres 17 with pgvector in Docker on `127.0.0.1:54329`, ready at `pg_isready`.
  2. `config`: writes the dev secrets key and `server.toml` into `~/.config/lifefs-devbuild` once.
  3. `server`: `lifefs-server serve` on `127.0.0.1:7421`, ready when `/health` answers. It logs
     to the dev log folder, so `just logs server` shows it.
  4. `tokens`: issues a device and a main window token on the dev database once, into
     `~/.config/lifefs-devbuild`. With the first device token it sets the notes folder to
     `~/.config/lifefs-devbuild/notes`, away from the live `~/Documents/lifefs/Meetings`. After
     `docker compose down -v` the old token files no longer match: delete them and the step
     issues new ones.
  5. `desktop`: builds the helpers, writes the dev native host manifest, then runs
     `cargo tauri dev` with Vite on port 1430. `LIFEFS_SERVER_URL` and `LIFEFS_TOKEN_DIR` point
     it at the dev server and its tokens.
  6. `logs`: `just logs`.
- The server and the desktop restart after a crash, 5 times at most. Neither reloads on save:
  restart the process from the process-compose UI.
- The dev stack never reads or writes `~/.config/lifefs`, which belongs to the live server on
  `127.0.0.1:7420`. `LIFEFS_DEV_DIR` names another folder for the dev state.
- The dev native host manifest goes into a Chrome profile of its own,
  `~/.config/lifefs-devbuild/chrome-profile`, and names the debug desktop binary. Every other Chrome
  profile keeps the installed app as its host. To capture a Meet call in dev, build the extension
  (`bun run --filter @lifefs/extension build`), start Chrome with
  `--user-data-dir="$HOME/.config/lifefs-devbuild/chrome-profile"`, and load `apps/extension/dist`
  as an unpacked extension once.
- `just dev afk-agents` copies the source to the VM, starts Postgres there and holds an SSH tunnel
  to the same local port. `just dev-stop` stops the stack and Postgres, and keeps the data.
- Dev builds use their own bundle id, data folder and URL scheme, listed in `config/app-ids.toml`.
  A dev build and an installed build run side by side without sharing data. Both use the native
  host name `app.lifefs.host`; the dev Chrome profile keeps them apart.
  Dev ids never reuse the old prototype's `app.lifefs.*.dev` or `lifefs-dev`.
- `just install-dev` builds the dev desktop app from the current checkout, installs it as
  `~/Applications/lifefs dev.app` and starts it. Run it after each merge to the integration branch.
  It does not write the native messaging manifest, so it captures no Meet call. Pause Slack
  huddles in the dev app's menu (Sources › Slack huddles) after the first install, so it captures
  no real huddle until the switch-over. The Mac owns that pause, not the server.
- `just logs [service]` follows the dev JSON-lines logs in readable form, times in UTC.

### Real data to test on (phase 1)

- `just db-snapshot <name>` and `just db-restore <name>` save and restore the dev database. Run a
  live check, inspect, restore, and run it again.
- `lifefs import mc` loads meeting-capture's history read-only, so every feature has months of
  real calls to run on.
- `oracle run --stage <s> [--meeting <id>]` runs one recorded meeting, or all of them, through a
  stage and diffs the output against meeting-capture's. It prints counts and ids, never content.
  `difft` shows a note diff when a human asks for it.
- Solo test calls: mc's `tools/meet-e2e` drives a real Meet call in a patchrome profile, with
  `say` as the speaker. A huddle test needs a second Slack account or a solo huddle.

### See every state machine (phase 2)

The desktop has a dev inspector (Cmd+Shift+D in dev builds, a debug toggle in release):

- Every live lifecycle (calls, jobs, outbox entries, source connections) with its current state
  and its transition history: time, from, to, cause.
- The event stream, filtered by `call.id` or `job.id`.
- Buttons: retry a job, reprocess from a step, dump recorders, save a debug bundle, open the trace
  in `lifefs debug journey`.
- Feature flags and debug mode, so a risky path can be turned on for one live run.

Each lifecycle declares its transitions as a table beside its `step` function. `step` rejects a
transition that is not in the table. The inspector and the docs site draw the state diagram from
the same table.

### Control the pipeline (phase 1)

- `lifefs jobs [--failed] [--kind <k>]` lists jobs with state, attempts and last error.
- `lifefs retry <job>`, `lifefs retry --failed --kind needs_code_fix` re-queue failed jobs.
- `lifefs reprocess <meeting> [--discard-edits] [--json]` reruns extraction and render on the
  meeting's stored transcript. `--discard-edits` replaces hand edits in the note file.
- `lifefs debug journey <call.id>` prints each stage of a call with times.

### Run a batch of live steps (phase 2)

`tools/live` (`lifefs-live`) runs the live-test steps of a batch of handoffs. The concept page
`apps/docs-site/content/live.mdx` lists its scenarios and drivers.

- A handoff writes each live-test step as a kit scenario line, such as `idle-drill` or
  `pipeline-cancel --llm claude-code`, with the evidence to expect. A step the kit has no scenario
  for adds one in `tools/live/src/scenarios/` in the same change.
- After the merge, the integrator passes every line, quoted, to one command:
  `scripts/vm.sh <worktree> timeout 3600 just live batch "idle-drill" "pipeline-cancel"`.
- `just live` builds the server, the CLI and the kit once. It runs the kit binary at the path
  cargo reports for that build, so a target dir or `CARGO_BUILD_TARGET` needs no extra setting. It
  needs `jq` to read that report. The batch takes a fresh database from a
  migrated template on the shared dev Postgres, starts the server on short timers, and runs the
  steps in order. A step that acts as the worker gets a database of its own.
- Every wait is bounded and names what it waited for. The batch stops at the first failed step
  with the reason, and drops every database it made, on a signal too.
- `just live run <scenario>` runs one step, to debug it. `just live sweep` drops the databases of
  deleted worktrees.
- Each line of evidence starts with the UTC time and the seconds since the start. The kit prints
  ids, states and counts, never a token, a config value or content.
- `meet-chrome` drives the real extension in headless Google Chrome on the VM, through
  `tools/live/chrome/drive.ts` (bun). Chrome loads `apps/extension/dist` with CDP
  `Extensions.loadUnpacked` over `--remote-debugging-pipe`, because branded Chrome ignores
  `--load-extension`. The profile's `NativeMessagingHosts` manifest starts the kit binary itself as
  the native host. A kit loop drains the host outbox to the server. A local HTTPS server serves the
  fake Meet page (`tools/live/chrome/fake-meet.html`), and `--host-resolver-rules` points
  `meet.google.com` at it. `LIFEFS_LIVE_CHROME` names another Chrome build. Playwright's Chromium
  hangs on its first page on the VM.

### The Slack huddle pass on the Mac

`just live-slack` runs one solo Slack huddle on the Mac against the `just dev` stack and writes a
timed report. The `slack-huddle` kit scenario covers the same server path on the VM in seconds,
with made-up past-timed lines.

The pass borrows three things and gives each back on every exit path, Ctrl-C included:

- Slack. The pass opens the channel with an `open -g` deep link, then starts and leaves the
  huddle through `lifefs-ax`.
- The system mic input. `SwitchAudioSource` sets it to `BlackHole 2ch`, and `say -a "BlackHole 2ch"`
  speaks into the huddle. The owner's input comes back at the end.
- Meeting Capture. The pass quits it and opens it again at the end.

| Step | Expected | Evidence |
|---|---|---|
| preflight | 3 s to 5 s | one line per check, each failure with its cause and fix |
| borrow the Mac | 2 s to 20 s | mc quit, input switched |
| huddle detected | 5 s to 10 s | the outbox `started` row, the server call |
| captions | 20 s to 35 s | three caption rows, the delay from speech to row |
| stems | 0 s to 5 s | the call folder and mic stem bytes, `capture_started` |
| tray Stop | 15 s to 30 s | `recording_stopped`, the stopped reader state, `user_stopped`, no row after |

- Every wait polls every 250 ms for the row, log line or file it expects.
  `tools/e2e/src/slack-live/timers.ts` holds every deadline. A deadline either mirrors a named
  lifefs constant, or is measured outside lifefs or chosen, with its evidence or cause. A caption
  gets 6.5 s after speech (`CAPTION_SEEN_MS`).
- The report is `.scratch/live-slack/<UTC time>/report.md`: the start and duration of each step,
  its outcome and its evidence. Stored times are UTC; IST stands beside them.
- One-time setup: copy `config/live-slack.example.json` to `config/live-slack.local.json` and fill
  in the team id, channel id and channel name. Set Slack's microphone to follow the system
  default. Grant the terminal Accessibility, Screen Recording and System Audio Recording. Install
  `switchaudio-osx` and `blackhole-2ch`. Quit the installed lifefs app before a pass.

`lifefs-ax` (`tools/ax`) presses, reads and waits for controls through the accessibility API, on
top of `crates/accessibility`. It finds a control by role, DOM id, description or title under a
known window, and prints one JSON line with the nodes it read and the time it took. Product crates
never depend on it. The concept page is `apps/docs-site/content/live-slack.mdx`.

`just replay-frames <folder or frames.jsonl>` runs the Meet frames a tab failed to read through the
extension's `MeetReader` (`tools/replay-frames`), checks each line with zod, and prints one line per
frame and a tally. lifefs writes no `frames.jsonl` itself: the host skips `frame_failed` messages,
so the tool reads a file from mc or one made by hand. On a Mac, `lifefs-capture windows
[--bundle-id <id>]` prints every ScreenCaptureKit window as a JSON array, for picking a window id.

### Break things on purpose (phase 3)

- `LIFEFS_CAPTURE_INJECT` runs meeting-capture's fault timetable (device loss, tap failure, helper
  hang) in debug builds.
- `LIFEFS_RETRY_DELAY_S` (whole seconds, debug builds only) replaces the wait of a new
  `waiting_retry` job with now plus that delay. The server reads it once at start and refuses to
  start on a bad value, naming the variable. Release builds ignore it.
- `kill -9` of the helper, the desktop or the server mid-call must leave playable stems and a
  resumable job. The inspector shows the recovery.

## Code review

### Shape of a change

- One feature per branch and worktree.
- Pass 1 (bring in) is one commit with the code as copied, renames and import fixes only. Pass 2
  (refactor) is separate commits. Review reads pass 2 as a diff against pass 1, so it sees only
  what changed in behaviour or structure.
- Every feature has a handoff file from `tools/port/handoff-template.md` with: source paths, what
  moved, behaviour changed on purpose, the lifecycle table, lint debt left, and live-test steps with
  the evidence to expect.

### Review tools

- `just review <branch> [base]` runs `just check`, prints the diff against `base` (default `main`)
  with `difft`, and lists files at 85% of their size cap or more.
- The `lifefs-review` skill checks the change against `docs/review-guidelines.md`.
- UI changes add `/impeccable audit`.
- Changes to lifecycles, concurrency, leases or the importer get a second review by a stronger
  model with the code, not the author's summary.
- A change is done when `just check` passes and review has no High or Medium finding. Its handoff
  lists live-test steps and the evidence to expect, but the change does not run them.
- Live runs happen once per batch of changes, after the batch is merged: a feature set, a phase or
  a round of review fixes. One `just live batch` runs every listed step. The batch is done when
  every step passes and shows its expected evidence.
- A fix agent runs a live step itself, with `just live run`, only when the bug cannot be
  understood without one.

## Phase map

| Phase | Lever |
|---|---|
| 0 | `just dev`, dev ids, `just logs`, `just review`, handoff template |
| 1 | DB snapshots, mc import, oracle, `lifefs jobs`, `retry`, `reprocess`, `debug journey` |
| 2 | Dev inspector with lifecycle tables and diagrams, `just live` batches |
| 3 | Fault injection, `kill -9` checks, Meet test calls |
