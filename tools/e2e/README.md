# End-to-end drivers

`just e2e meet` and `just e2e huddle` run a real call through patchrome and check the pipeline.
`just e2e audio` renders the spoken script. `just e2e assert tools/e2e/fixtures/meet-evidence.json`
evaluates saved evidence. Neither needs an account.

## Accounts

- Host profile (default `lifefs-host`): a patchrome profile signed in as the owner, with the lifefs
  extension loaded. The owner's account is the host, never the bot.
- Bot profile (default `lifefs-bot`): a patchrome debug profile signed in as a second Google test
  account. Debug mode gives the driver `cdp`, which installs the fake microphone before Meet loads.
- Logins live in patchrome's profile folders. Never save a login or state file in this repo.

```sh
npx -y patchrome@latest profile create lifefs-bot --mode debug
npx -y patchrome@latest --profile lifefs-bot login https://meet.google.com --until 'https://meet.google.com/*'
npx -y patchrome@latest --profile lifefs-host login https://meet.google.com --until 'https://meet.google.com/*'
```

## What the run needs

- macOS (`say`, `afconvert`).
- `lifefs` on PATH, or `LIFEFS_BIN`, with `check-quotes`, `reprocess` and `observations stats`, each
  taking `--json`. The run stops at preflight when one is missing.
- The lifefs desktop app and server running, and the notes folder set (`--notes-dir`).

Reports go to `.scratch/<UTC date>-e2e/<kind>-<run>.json`. Console times are IST.
Known Meet traps: `docs/port/meeting-capture-spec.md` F28.

## Meet on the run's own app

`just e2e meet-app --extension-id <id> --browser-data-dir <folder>` builds the dev app, copies it to
the work folder, signs it with the `lifefs Dev` certificate (or `LIFEFS_DEV_SIGNING_IDENTITY`) and
starts it with its own `LIFEFS_DATA_DIR`. It points the native host manifest in the host Chrome's
data folder at a wrapper that sets the same folder. Besides the `meet` checks it checks:

- the chat line arrives within 15 s of the send;
- popup Stop then Resume log `recording_stopped` and `recording_resumed`, and captions return;
- the app presses the tab video shortcut with no click, nothing is typed into the page, and video
  fragments are written;
- Meet's caption box never shows in a `health` line.

Needs the host profile's Chrome open on its data folder and the owner's server reachable from the
app.

## Run on this Mac's dev app, alone

1. `just dev`. With no terminal (an agent's shell), set `PC_DISABLE_TUI=true`. If process-compose
   hangs, run the steps of `scripts/dev-stack.sh` by hand: `config`, `server`, `tokens`, `desktop`.
2. `bun tools/e2e/src/host-setup.ts`. It builds the extension, writes the dev native host manifest
   into the host profile's Chrome and loads the extension there. It prints the extension id and
   whether the profile is signed in. Sign in once with the `login` line it prints.
3. `LIFEFS_BIN=<target>/debug/lifefs DATABASE_URL=postgres://lifefs@127.0.0.1:54329/lifefs
   just e2e meet --solo --notes-dir ~/.config/lifefs-devbuild/notes`. The CLI reads the
   database directly for its stats and quote checks.

`--solo` needs no bot account: the host speaks both parts of the script through the fake mic and
stays in the call, so a solo run does not cover a participant who leaves and rejoins.

## Traps met on live runs

- Meet refuses a guest who is not signed in from an automated browser ("You can't join this video
  call"), even after the "Your name" step. A bot needs its own Google account, or use `--solo`.
- `patchrome cdp Page.addScriptToEvaluateOnNewDocument` lasts only for that one command's CDP
  session, so the next page load runs without it. The driver attaches to the tab over its own
  browser-level DevTools socket (`addInitScript` in `devtools.ts`), holds it for the run, and
  then moves the tab with `goto`. Installing the fake mic after Meet loads does not work: Meet
  has already opened the real (silent) mic, and mute and unmute reuse that track, so Meet makes
  no captions and the call ends `too_short`.
- Meet reads `navigator.permissions` before it opens media, and a "prompt" state makes it show a
  "Do you want people to see and hear you" dialog that covers "Join now". `fake-mic.js` reports
  microphone and camera as granted. Meet may then doubt the canvas camera and label the button
  "Join now without camera"; the driver matches both labels.
- On Meet, an AudioContext made at document start stays suspended, and `resume()` never settles,
  even in a CDP user gesture. One made after the page loads runs. `fake-mic.js` makes its audio
  at the first `getUserMedia` call, and `__lifefsSpeak` fails after 3 s if audio is suspended.
  The driver still calls it as a user gesture (`TabDevTools.evaluateAsGesture`), as
  `patchrome eval` gives none.
- A permission grant through `patchrome cdp` ends with that command too. With no microphone grant
  Meet shows "Microphone problem" and never asks `getUserMedia`. The solo driver holds a
  browser-level DevTools socket (`devtools.ts`) open for the run and grants there.
- `patchrome open` makes a new tab; `goto` keeps the current one.
- `fake-mic.js` names `__SPEECH_PARTS__` in its `global` comment too: `fakeMicScript` fills only
  the `const parts` line, and fails if that line is gone.
- An extension loaded with `Extensions.loadUnpacked` is gone after Chrome restarts, and the patchrome
  daemon restarts Chrome on a new release or a `login`. The solo driver loads it at every run start.
- `patchrome cdp` talks to a tab. `Extensions.loadUnpacked` is browser-level and needs the
  DevTools endpoint in `<user data>/DevToolsActivePort`; `host-setup.ts` does this.
- `patchrome state import google.com` cannot read Chrome's data folder from a terminal on
  macOS (App Data protection), and Google sessions are device-bound anyway: sign in with `login`.
- `apps/extension/dist` is not rebuilt by `just dev`. A stale build speaks an old protocol and gets
  `protocol_mismatch`; `host-setup.ts` rebuilds it.
- A newer `pgvector/pgvector` image warns of a collation version mismatch on every connection.
  Snapshot, then `REINDEX DATABASE` and `ALTER DATABASE ... REFRESH COLLATION VERSION` on
  `lifefs`, `postgres` and `template1`.
- The desktop frontend needs `bun install` at the repo root first (vite).
- Disk: a debug build and its caches need about 20 GB free. Free space with
  `rm -rf <target>/debug/incremental`, `bun pm cache rm` and the sccache folder.
- Slack's huddle uses the microphone picked in Slack ("(Preferred)" in its Audio settings menu),
  not the system input, so `say` into BlackHole reached nothing and Slack made no captions. The
  huddle pass picks BlackHole in that menu for the test huddle; the owner's saved pick is kept.
  The open menu is Slack's focused window: `lifefs-ax` finds its items with `--root
  focused-window` and reads none of them with `any-window`.
- `just live-slack` checks the dev services directly (Postgres, the server's `/health`, the
  desktop process), so it runs whether the stack came from `just dev` or `scripts/dev-stack.sh`.
- The huddle reader ends a huddle about 20 s after Slack's huddle window closes. A huddle started
  sooner joins the old one with no `started` line, so `just live-slack` waits for the reader's
  `ended` line before it starts its huddle.
- `cargo tauri dev` rebuilds and restarts the dev app on any Rust edit. A restart ends a model
  install or a capture in progress. Make Rust edits before a live run, not during it.
- The extension's worker takes Stop and Resume only from the toolbar popup. A popup page opened
  in a tab has a sender tab, and the worker drops it with no log line. The driver opens the real
  popup with `chrome.action.openPopup()` from the worker over DevTools and clicks its buttons.
- The desktop app logs "pressed the arm tab video shortcut into the browser". The shortcut check
  matches that text.
- A dev data folder with no speech set holds every call media job ("the voice detector is not
  installed"). Install speech recognition in Settings, Recording, before a run that checks
  `call.mp4`.
- A toolbar popup opened over a window in the background closes at once. The driver raises the
  Meet tab with `Page.bringToFront`, then calls `chrome.action.openPopup()` from the worker.
- A note is written before the call's audio is transcribed and extracted again. The driver waits
  until the meeting has no queued, leased or waiting job, then reads the note, checks quotes and
  reprocesses.
- Known gap, 2026-12-09: the chat check fails. Meet shows the sent line, but neither `fetch`,
  XHR nor `sendBeacon` in the page carries it after load, so the extension's
  `CreateMeetingMessage` hook never sees it. meeting-capture has the same hook. A Network trace
  of the send is the next step.
