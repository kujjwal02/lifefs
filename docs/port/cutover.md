# meeting-capture to lifefs: cutover plan

Read on 2026-11-18 14:25 IST from the live Mac, meeting-capture v0.14.0 (`9ea7e3a`), and the lifefs
docs. Everything was read only. `MC` below means
`~/Library/Application Support/com.ujjwalkumar.meetingcapture`. Source paths are relative to
`~/Documents/personal/meeting-capture`.

lifefs never connects to meeting-capture, and the two apps never run at the same time. Phase 2
builds no tool that reads mc's data, logs or settings. lifefs runs alone for a proof week on real
calls, with mc used only for Zoom and Teams while lifefs is quit. Old notes are copied by hand
later; `lifefs import mc` reads old transcripts from them (decision 99). The cutover follows the
proof. Phase 3 records audio for Meet calls and huddles only, so mc stays in use for Zoom and Teams
until lifefs detects those calls. Stages S2 (shadow render), S3 (shadow run on live logs) and S4
(side-by-side capture) do not exist. The stage numbers S0, S1, S5 and S6 stay.

## 1. Live state inventory

### Data folder (`MC`)

| Entry | Size | Count | What it holds |
|---|---|---|---|
| `settings.toml` | 3.3 KB, mode 0600 | 1 | Keys: `my_name`; `[google]` `client_id`, `client_secret`, `accounts`, `[google.refresh_tokens]`; `[llm]` `provider`; `[transcription]` `provider`, `api_key`; `[drive]` `enabled`, `account`, `refresh_token`, `root_folder`; `[slack]` `read_captions`, `auto_start_captions`, `min_huddle_seconds`; `[meet]` `hide_captions`. No vault or time zone key, so defaults apply |
| `jobs.sqlite` (+ 4.1 MB WAL, shm, `.lock`) | 0.9 MB | 142 rows | Job store, see below. Live: row 142 landed during this read |
| `browser-calls/` | 86 MB | 80 `.jsonl` + 4 `.rejoin` | Meet event logs, 2026-10-19 to 2026-11-18. 298,100 `caption`, 1,889 `health`, 483 `roster`, 84 `call_started`, 84 `call_ended`, 41 `chat` lines. 3 `call_ended` lines have no `seq` (app-written idle ends) |
| `browser-calls.sock` | socket | 1 | Native host to app socket, 0600 |
| `huddles/` | 9.9 MB | 44 `.jsonl` | Huddle logs (schema 1), 2026-10-17 to 2026-11-18. 51,606 `row`, 148 `overlay`, 112 `tile`, 44 `started`, 44 `ended`, 45 `captions_tab_pressed`, 41 `health`, 41 `language` lines |
| `payloads/` | 856 KB | 35 `.json` | Retired TranscripTonic webhook bodies, 2026-10-16 to 10-19. TranscripTonic is out of scope for lifefs (decision 41) |
| `calls/` | 3.1 GB | 72 folders, 4,763 files | 53 Meet + 19 huddle folders, plus `media-purge-run.json`. 38 WAV (1.35 GB), 14 `call.mp4` (1.27 GB), 3,944 `.m4s` fragments (0.5 GB), 72 `audio.json`, 61 `video.json`, 72 `finalize.json`, 29 `media-first-seen.json`, 55 `drive.json` (54 `media_deleted`, 1 `uploaded`), 37 `stt/` folders (37 `choice.json`, 34+34 window replies, 32+30 clip replies, 25 `coherence.json`) |
| `debug/` | 530 MB | 61 call folders, 287 files | Flight recorder, frames, metrics, 2026-11-04 onward |
| `logs/` | 89 MB | 64 files | `app`, `env`, `mc`, `mc-capture`, `metrics`, `native-host` daily JSONL, 14-day retention |
| `mc-meet/` | 256 KB | 28 files | Unpacked extension v0.14.0 that Chrome loads |
| `open-calls.json` | 29 B | 0 calls open | Cross-process keep list |
| `note-staging/`, `claude-code/`, `debug-reports/` | empty | 0 | Staging for atomic note writes; runner scratch |

No `note.md.j2` override and no `slack-layouts/` override exist (config dir equals data dir on
macOS, `crates/pipeline/src/settings/app_dirs.rs:36`).

### Job store (`jobs.sqlite`, `user_version` 5)

One table `meetings` with 24 columns: `id`, `input_kind`, `input_path` (absolute, under `MC`),
`input_revision`, `started_at`, `title`, `finished_step`, `failure`, `failure_kind`, `retry_count`,
`calendar_match_json`, `extraction_json`, `extraction_provider`, `extraction_attempts`,
`extraction_error`, `next_extraction_at_ms`, `note_path`, `note_sha256`, `pending_note_sha256s`,
`note_section_sha256s` (lines of `<section> <sha256>`), `run_token`, `run_renewed_at_ms`,
`created_at`, `updated_at`. Unique indexes on `(input_kind, started_at)` and `note_path`.

| `input_kind` | written, no failure | written, `failure_kind = extraction` |
|---|---|---|
| `browser-call-log` | 63 | 9 |
| `slack-huddle-log` | 34 (now 35) | 2 |
| `transcriptonic-payload` (TranscripTonic, out of scope: decision 41) | 33 | 0 |

- All rows have `note_path`; 130 have `extraction_json`; all 11 failures read "claude-code/sonnet is
  not signed in". No row is leased, pending or waiting for retry. 7 rows have `input_revision > 1`.
- `calendar_match_json`: 66 matched (`account`, `event_id`, `title`, `invited` or `attendees`), 75
  null.
- Rows span `started_at` 2026-07-20 to 2026-11-18. Extraction provider is `claude-code/sonnet` on
  all.
- 8 Meet logs and 9 huddle logs have no row: short calls that made no note.

### Notes in `~/knowledge` (a Syncthing folder, not a git repo)

- `areas/meetings/YYYY/MM/`: 138 `.md`, 137 with `%% mc:begin` markers, plus `README.md`.
- Sections per note: `details`, `summary`, `decisions`, `action-items`, `open-questions`,
  `my-commitments`, `caption-fixes`, `transcript` (137 each), `recording` (66).
- 66 notes hold 100 `meetingcapture://call/<folder>/<target>` links: 66 `folder`, 12 `mic`,
  12 `remote`, 10 `video`.
- Frontmatter `source`: 67 `meet-extension`, 35 `slack-huddle`, 5 `recorder`, and 30
  `transcriptonic` (out of scope: decision 41). `meeting_id` is the job row id.
- 111 of 137 tracked notes match `note_sha256`; 26 differ (user edits or rewrites since).
- 4 rows point at deleted notes (ids 1, 2, 3, 29). One marked note sits in `inbox/_trash/` with
  `meeting_id: 33`, a row that no longer exists (merged away).

### Outside the data folder

| Item | Value |
|---|---|
| App | `/Applications/Meeting Capture.app`, bundle id `com.ujjwalkumar.meetingcapture`, pid 2031 running |
| LaunchAgent | `~/Library/LaunchAgents/Meeting Capture.plist`, label `Meeting Capture`, `RunAtLoad`, loaded in `launchctl` |
| Homebrew | cask `meeting-capture` 0.14.0 from `kujjwal02/tap`, `auto_updates`; `uninstall quit`; `zap trash` deletes `MC`, `~/Library/Caches/meeting-capture`, `~/Library/WebKit/meeting-capture` |
| Updater | tauri-plugin-updater, hourly, `github.com/kujjwal02/meeting-capture/releases/latest/download/latest.json`, signed (`crates/app/tauri.conf.json:33-40`) |
| Native host | name `com.meetingcapture.app` (`crates/native-host/src/lib.rs:22`), file `com.meetingcapture.app.json`, origin `chrome-extension://pbpjeihgfeefjehjnjknnefomhkblcfk/`. Present for Chrome, Chromium, Brave, Edge; absent for Arc, Vivaldi, Chrome Beta, Canary |
| Extension | mc-meet, id `pbpjeihgfeefjehjnjknnefomhkblcfk` (pinned by `key`), loaded unpacked from `MC/mc-meet`. Chrome profile prefs were not readable from the sandbox; check `chrome://extensions` per browser |
| URL scheme | `meetingcapture:` (`tauri.conf.json:42-46`). LaunchServices lists 7 claimants: `/Applications`, `meeting-capture/target/release/bundle/macos/Meeting Capture.app`, 5 stale `/Volumes/dmg.*` mounts |
| Keychain | generic password `svce=com.ujjwalkumar.meetingcapture`, `acct=google-client-secret` (2026-10-17, legacy; current code has no Keychain use). Code-signing identities "Meeting Capture" and "Meeting Capture Dev" |
| Other folders | `~/Library/Caches/com.ujjwalkumar.meetingcapture` (8 KB), `~/Library/WebKit/com.ujjwalkumar.meetingcapture` (312 KB), `~/Library/WebKit/meeting-capture` (708 KB), `~/Library/Preferences/com.ujjwalkumar.meetingcapture.plist` |
| TCC | Not readable without Full Disk Access. Expected grants: Microphone, Audio capture (tap), Screen Recording, Accessibility (huddle reader and shortcut press). Check in System Settings > Privacy |
| Aggregate device | HAL UIDs `com.ujjwalkumar.meetingcapture.tap` and `.tap.fallback` (`crates/capture/src/mac/tap.rs:23-26`) |

### Leftover lifefs prototype (not meeting-capture, but it clashes)

`~/Applications/lifefs Dev.app` (bundle `app.lifefs.desktop.dev` 0.1.0, scheme `lifefs-dev`, built
2026-11-14), data in `~/Library/Application Support/app.lifefs.desktop.dev` (353 MB, settings with
`[meetings]`, `[call_apps]`, `[vault]`), host `app.lifefs.host.dev` for extension
`bnoemepjmelkpfgbblminicepkbjjbfi` in 6 browsers, 5 Keychain items. Not running now. The lifefs repo
has no commits, so this is an earlier build. Its app, data folders and 6 host manifests were moved
to `~/.Trash/lifefs-dev-old-2026-11-18` on 2026-11-18. Its 5 Keychain items and its loaded extension
remain; remove both before stage 5.

## 2. Coexistence

| Resource | Verdict | Why |
|---|---|---|
| Two Meet page hooks in one tab | Clash | mc-meet wraps `RTCPeerConnection` in the MAIN world and guards with `window.__mcMeetHookInstalled` (`extension/page-hook.js:10-11`). A port that keeps the guard name goes inert. One with a new name captures the other's wrapper as "native" `createDataChannel` (`page-hook.js:397`), so each reads the other's own channels as Meet's, and mc-meet's close block (`page-hook.js:408-417`) stops lifefs closing its own caption channels |
| Captions button presses | Clash | Policy presses only while the control has not read on; a second press after Meet accepts one stops the stream (`extension/content/caption-source.js:26-27`, `content/main.js:298-332`). Two independent policies race inside the 1 s window |
| `tabCapture` of the Meet tab | Clash | One active capture per tab; the second `getMediaStreamId` fails (`extension/tab-video.js:297`) |
| Extension shortcut `Command+Shift+U` | Clash if reused | Chrome binds a key to one extension; the app posts it by CGEvent into Chrome (`extension/manifest.json:26`, `browser-shortcut` crate) |
| Native host name and socket | Safe | Distinct names and data folders. Same name would let one app overwrite the other's manifest at launch (`docs/09-meet-extension.md:546-548`) |
| Host-mode relaunch | Clash at switch | A worker with queued events starts mc through host mode, and that app re-points the manifests at itself (`docs/09-meet-extension.md:546-548`). Quitting mc with mc-meet enabled does not keep it quit |
| Slack huddle AX reader | Safe for Slack, clash for notes | AX reads are read only. A press happens only when the tab lacks its active class (`crates/huddle-captions/src/mac/huddle.rs:112-131`), and the tab is a selector, not a toggle, so a second reader does no harm. Both apps would write a huddle note |
| Core Audio tap | Safe with own UIDs | HAL refuses a second aggregate with a UID in use (`tap.rs:20-26`). Taps and cpal mic streams can coexist. Never add the output device to the aggregate (blocks Zoom and Slack joins) |
| Mic-holder detection (mrec `detect`) | Safe | Allow-list of call apps (`meeting-recording-src/crates/detect/src/mapping.rs:25-41`); Meeting Capture's own mic use maps to nothing unless unknown-app detection is on. Exclude `com.ujjwalkumar.meetingcapture` anyway |
| TCP ports | Safe | mc listens on none; OAuth loopback binds port 0 (`crates/pipeline/src/google.rs:281`). `lsof` shows no listener for pid 2031 |
| Note paths | Safe for paths, clash for notes | lifefs writes in `notes.folder`, never in mc's notes folder (decision 99), so no path collides. mc skips a path when a file exists, then tries `-<id>.md` (`crates/pipeline/src/vault/note_path.rs:11-24, 37-38`). Both apps recording one meeting still give two notes, one per folder |
| Markers and hashes | Safe | mc accepts a note only if its whole-file SHA-256 is one it wrote (`vault/mod.rs:283-296`). lifefs never rewrites an mc note, so mc's hashes stay valid |
| `meetingcapture://` scheme | Clash | LaunchServices picks one claimant; with 7 bundles listed the handler is not deterministic |
| Single instance, LaunchAgent, updater | Safe | Keyed by bundle id and product name |
| Google OAuth client | Safe if not revoked | Several refresh tokens per client and account are allowed. Google revokes a grant (one account under one client), so revoking any lifefs token of mc's grant ends mc's access too. lifefs records per account that mc holds a grant under mc's client id (`meeting_capture_grants`): `lifefs import mc` and `lifefs sources sign-in --import-account` add the record, and a lifefs sign-in again keeps it. A client change (`lifefs secrets set google.client_id` or the app) drops the token of each such account but leaves its grant at Google while the old client id equals the recorded one, and the reply and the app count it as left at Google. Removing such an account in lifefs revokes its grant, and its Remove confirmation warns that meeting-capture may lose its access. lifefs runs independently of mc and never tracks an mc sign-in made after the import |

Rule that follows: one app runs at a time. Quit mc before starting lifefs, and the reverse.

## 3. Import

This table is the format reference for the importer. The
importer, `lifefs import mc --data-dir <backup>`, reads an S0 backup and, for transcripts, the
notes of the meetings it imports. It opens SQLite with `mode=ro` and never writes under `MC` or
the vault. Re-import is a no-op by `(source_id, external_id)` and hash. Phase 2 does not run it
against live mc data.

| Item | Format | lifefs mapping | Reprocess safe? |
|---|---|---|---|
| Meet logs `browser-calls/*.jsonl` | JSONL `{seq, received_at, event}`, append-only | One observation per line, source `meet`, `external_id = <log stem>:<line no>` (3 lines lack `seq`). A line whose hash changes is a conflict to report, never an overwrite. Call id = log stem = call folder name | Yes, parsing is pure |
| `.rejoin` files | session id to log name | Not imported. Live-only; history already sits in the log. Switch with no call in the last 10 min |  |
| Huddle logs `huddles/*.jsonl` | JSONL schema 1 | Observation per line, source `slack-huddle`, same key scheme | Yes |
| TranscripTonic `payloads/*.json` and their job rows | JSON webhook body | Out of scope (decision 41). Skipped legacy input: a full import counts the files as `skipped_legacy.payload_files` and the rows under `jobs.by_input_kind`, and writes no record | Not imported |
| Job rows | SQLite | Derived `Meeting` with `legacy_mc_id`, `input_revision`, one job row per step: `Succeeded`, or `Failed { kind: Transient }` for a failed extraction, pipeline version `mc-0.14.0` | Row import yes; recompute no |
| `calendar_match_json` | JSON | Observation `mc-legacy/<id>/calendar-match` (event snapshot at match time) plus derived match record. Never re-match history: edited or deleted events would change titles and paths | No |
| `extraction_json` | JSON, 6 lists with line citations | Derived extraction record, provider `claude-code/sonnet`, version `mc-0.14.0` | No for 130 rows (non-deterministic, rewrites text). Yes for the 11 `needs-extraction` rows, after the switch |
| Transcript | The note's `## Transcript` section, `**[m:ss] Speaker:** text ^s<n>` per line, rendered by mc from log plus `stt/` | Read from the note at the row's `note_path` when its front matter `meeting_id` is the row id. Stored as the meeting's `meeting_transcripts` row with provenance `mc_note`, verdict `kept`, version `mc-0.14.0` (decision 99). The report counts notes with no transcript section, a deleted note, or another `meeting_id` | No: the note is the only copy, and re-STT bills again |
| `stt/*.json` | Deepgram replies keyed by request options and sample SHA-256 | Import as an STT reply cache with the same key | Re-STT no: 54 calls have media only on Drive, and it bills again |
| Call folders | WAV, MP4, HLS, `audio.json`, `video.json`, `finalize.json`, `drive.json` | Media index: folder name to local path or Drive file ids. `Call` state: `Finalized` or `Archived` from `drive.json`. The store reads the index for the player of an imported meeting | Files stay in place until stage 6. `scripts/clone-mc-calls.sh` clones them into the dev app's calls folder |
| Note path | `note_path` | Read once for the note's transcript; no record kept (decision 102) | n/a |
| Deleted notes (4) | path missing | No transcript; nothing recorded | n/a |
| Settings | TOML with secrets | `my_name`, Google client, accounts, refresh tokens, Deepgram key, Drive account, token, root folder, Slack and Meet flags into lifefs config and secret store. Never log values | n/a |
| `logs/`, `debug/` | Telemetry JSONL | Not imported. Copy into the stage 6 archive for replay | n/a |

## 4. Note ownership

lifefs and mc are isolated (decision 99). mc's notes stay mc's. lifefs writes its own notes in
`notes.folder`, a folder of its own and never mc's notes folder in the vault, in its own
structure. It never writes, adopts or mirrors mc's note files or paths. mc's transcripts, calendar
matches and transcription keys are input to lifefs's notes.

1. The importer reads mc's notes only for transcripts, at the path mc's job store in the backup
   gives. It keeps no record of the note file (decision 102).
2. A note moved inside the vault counts as deleted, and its transcript is not read.
3. Deep links: lifefs registers `meetingcapture` and resolves `call/<folder>/<target>` (`video`,
   `folder`, `mic/<n>`, `remote/<n>`) through the media index, falling back to the Drive copy from
   `drive.json` as `crates/app/src/media_links.rs:144-195` does. New notes may use a lifefs scheme;
   old links in mc's notes are never rewritten.
4. The purge of a deleted imported meeting leaves its mc note in the vault (decision 101).

## 5. Staged cutover

Before every stage that touches the vault: APFS snapshot (`tmutil localsnapshot`) and a tarball of
`~/knowledge/areas/meetings`. Do not publish a meeting-capture release during the cutover.

### Stage 0: freeze and back up (no lifefs needed)

`just mc-backup [dest]` runs these steps. `dest` defaults to `~/lifefs-backups/mc-<UTC date>`,
and the recipe stops when `dest` exists.

- `sqlite3 'file:MC/jobs.sqlite?mode=ro' ".backup <dest>/mc-jobs-<UTC date>.sqlite"`, then
  `PRAGMA journal_mode=DELETE` on the copy. The copy keeps WAL mode otherwise, and a read-only open
  of it fails without a `-shm` file.
- Clone each entry of `MC` except the socket into `<dest>/mc` (`cp -c`, APFS clone, near zero
  space).
- `scripts/mc-counts.ts` counts the clone and the job copy into `<dest>/counts.json`: Meet lines
  per `event.kind`, lines without `seq`, `.rejoin` files skipped, huddle lines per `event`,
  `payloads/` files as `skipped_legacy.payload_files`, job rows by state and by `input_kind`, call
  folders and `stt/` folders.
  It prints the same JSON. S1 compares against this file.
- Decide on the lifefs Dev prototype: quit it, remove its 6 host manifests, or rename the new
  lifefs ids so they never reuse `app.lifefs.*.dev`.
- Rollback: nothing changed.

### Stage 1: import dry run

Needs: phase 1 spine (`core`, `store`, observations, CLI) and the importer. The importer stores
raw lines; the Meet and huddle parsers come in phase 2.

- Run the import twice. Counts must equal the S0 counts file (lines per type, skipped payload
  files, job rows, STT caches, call folders). The second run adds 0.
- Rollback: drop the lifefs database.

### Stages 2 to 4

None. The shadow render, the shadow run and side-by-side capture are dropped. The proof week in
phase 2 (5 Meet calls and 3 huddles, with the e2e drivers) and the phase 3 capture tests take
their place. Test Meet calls run in a patchrome Chrome profile without mc-meet. Never enable both
extensions in one profile.

### Stage 5: switch (quiet hour, no event in the next 2 h on either calendar)

Needs: phase 3, which covers Meet and huddles, and mic-holder detection for Zoom and Teams
(`docs/tech-debt.md`). Sign off any video or Drive archive gap with the user first: calls in that
window keep no video, or local media grows by about 230 MB per hour. Install lifefs from a release
first, as `docs/install.md` describes.

| # | Step | Check | Rollback |
|---|---|---|---|
| 1 | Close every Meet tab and leave any huddle | mc tray shows no call; `open-calls.json` empty | n/a |
| 2 | Wait for mc to settle | No row leased; mc-meet popup shows an empty queue | n/a |
| 3 | Turn off "Start at login" in the mc tray | plist gone or disabled | Turn it on |
| 4 | Disable (not remove) mc-meet in every browser that has it | `chrome://extensions` shows it off | Enable it |
| 5 | Quit mc from the tray | `pgrep -f "Meeting Capture.app"` prints nothing, 2 min later still nothing | Open the app |
| 6 | Run `lifefs import mc` on a fresh backup, which stores old transcripts from mc's notes (decision 99). Leave `notes.folder` at lifefs's own folder, outside mc's notes folder | The import report ends `verdict: pass`; `notes.folder` is not under the vault; the vault's note count is the same before and after | n/a: the import writes nothing in the vault |
| 7 | Point `meetingcapture:` at lifefs (`lsregister -f` on lifefs.app) | `open meetingcapture://call/<folder>/folder` opens the folder | `lsregister -f` on mc's app |
| 8 | Enable the lifefs extension, huddle reader (auto press on), capture, projector to `notes.folder` | lifefs tray shows ready | Disable all four |
| 9 | Solo Meet test call and solo huddle | One note each, in `notes.folder` and none in the vault | See below |

Rollback of the whole switch: run steps 8, 7, 5, 4, 3 in reverse with their rollback column. Notes
lifefs wrote stay in its own folder: mc has no row for them and never sees them. To switch again,
run steps 1 to 9; step 6 copies the meetings mc recorded in between.

A lifefs server rolled back past a change that adds a call audio line kind, such as
`language_check_complete`, cannot read stored lines of that kind. The error names `payload.type`,
the stored value and the kinds it knows. The erase and the delete of a meeting with such a line
then fail and write nothing. Roll the server forward to clear them.

### Stage 6: soak, then uninstall mc

Soak 3 weeks with mc stopped but installed. Then re-extract the 11 `needs-extraction` meetings
through section splice. In this order:

1. Copy `MC/calls/` into the lifefs media store with SHA-256 per file. Point the media index at it.
   Check 10 deep links of each target kind. The media index has a reader: the player of an
   imported meeting. For the dev app, `scripts/clone-mc-calls.sh --apply` does the copy as APFS
   clones into the app's calls folder.
2. Archive the rest of `MC` (settings 0600 inside) and keep it 90 days.
3. Remove mc-meet from every browser. This deletes its `chrome.storage.local` queue, so check that
   it is empty first.
4. `brew uninstall --cask meeting-capture`. Never pass `--zap`: it deletes `MC`.
5. Delete `~/Library/LaunchAgents/Meeting Capture.plist` if it is still there.
6. Delete `com.meetingcapture.app.json` from the Chrome, Chromium, Brave and Edge
   `NativeMessagingHosts` folders.
7. `lsregister -u` the bundle in `meeting-capture/target/release/bundle/macos/` and the stale DMG
   paths. Re-check step 7 of stage 5.
8. `tccutil reset All com.ujjwalkumar.meetingcapture`.
9. Delete the Keychain item `com.ujjwalkumar.meetingcapture` / `google-client-secret`. Delete the
   signing identities only when no mc rebuild is wanted.
10. Do not revoke mc's Google grant if lifefs uses the same OAuth client and tokens.
11. Delete `~/Library/Caches/*meetingcapture*`, `~/Library/WebKit/*meeting*`, the Preferences plist.
    Delete `MC` after 90 days.

Rollback after uninstall:

- `brew install --cask meeting-capture`.
- Restore `MC` from the archive. The app re-registers its host manifests at launch.
- Load mc-meet from `MC/mc-meet`.

## 6. Risks by impact

High:

1. `--zap` or deleting `MC` early loses 3.1 GB of media. 17 call folders have no Drive copy, and
   the job store holds the only record of which note text mc wrote. Fix: never zap; archive first.
2. Two capture owners for one meeting give a second note with an id suffix. mc then sees lifefs
   writes as user edits. Fix: one app at a time, the switch checklist.
3. Two Meet extensions in one tab: a guard collision, a double captions press that stops the stream,
   or a failed tab capture. Each loses a meeting's captions or video. Fix: never both enabled;
   disable mc-meet before enabling lifefs.
4. mc relaunched by host mode after "quit" captures beside lifefs. Fix: disable mc-meet before quit;
   `pgrep` check.
5. A meeting in the switch gap, or un-acked mc-meet events lost on removal. Fix: quiet hour, empty
   queue, disable rather than remove until stage 6.
6. Re-running calendar match or extraction on history rewrites 111 unedited notes and can move
   paths. Syncthing spreads the churn. Fix: freeze imported derived records.
7. Switching before audio capture and STT fallback works. 34 of 72 calls sent windows to Deepgram;
   without it, calls whose captions failed lose their transcript. Fix: gate stage 5 on phase 3.

Medium:

1. Deep links break: 100 links in 66 notes; 54 calls resolve only through `drive.json`; 7 bundles
   claim the scheme.
2. The projector recreates the 4 deleted notes or the trashed note. Fix: lifefs writes only in
   `notes.folder`, never in mc's notes (decision 101).
3. A write over the 26 edited notes overwrites the edits. Fix: lifefs never writes mc's notes
   (decisions 101 and 102).
4. Secrets: Google refresh tokens break when the consent screen is in Testing or the grant is
   revoked. Token values must never reach logs or `.scratch`.
5. claude-code "not signed in" for a tray process (all 11 current failures) recurs in lifefs's
   runner.
6. A copy races a live call: logs append on rejoin, and the job store is in WAL. Fix: quit mc
   first, copy from the S0 backup.
7. The lifefs Dev prototype has meeting capture settings and a registered host. Launching it would
   add a third writer, and reusing its ids would clash.
8. Huddle duplicates inside lifefs: mic-holder detection for Slack plus the AX reader open two calls
   for one huddle.
9. A huddle in progress at the switch splits into two notes (huddle logs do not resume after
   restart).
10. Unknown: whether another Mac on this Syncthing folder runs mc. If one does, it keeps writing
    notes.

Low:

- TCC prompts for lifefs, with the monthly Screen Recording expiry.
- `logs/` and `debug/` are not imported, so replay of old calls needs the archive.
- An mc release during the cutover changes the baseline.
- Shortcut and aggregate UID reuse if constants are copied.

Run `lifefs import mc` on the Mac that holds the notes vault. The importer reads note files outside
the backup to tell kept notes from deleted ones, and the vault folder defaults to the home folder of
the importing machine.
