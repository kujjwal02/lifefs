// Every deadline of the live pass. Some mirror a lifefs constant and name it, so a change there is
// found here with one grep. The rest are measured outside lifefs or chosen, each with its evidence
// or its cause.

// Mirrors a lifefs constant.

/** crates/huddle-captions/src/mac/mod.rs POLL_INTERVAL */
const READER_POLL_MS = 500;
/** crates/huddle-captions/src/mac/watcher.rs DISCOVERY_INTERVAL */
const WINDOW_DISCOVERY_MS = 2_000;
/** crates/huddle-captions/src/lifecycle.rs MISSED_POLLS_TO_DECIDE */
const WINDOW_CLOSE_MISSES = 3;
/** apps/desktop/src-tauri/src/outbox_drain.rs IDLE_WAIT */
const OUTBOX_IDLE_WAIT_MS = 2_000;
/** apps/desktop/src-tauri/src/live_calls.rs READ_EVERY */
const LIVE_CALLS_READ_MS = 10_000;
/** crates/capture-supervisor/src/run.rs SPAWN_LIMIT: the first audio sample may take this long */
export const SPAWN_LIMIT_MS = 30_000;
/** crates/pipelines/meetings/src/short_call.rs MIN_CAPTION_SEGMENTS */
export const MIN_CAPTION_SEGMENTS = 3;
/** tools/ax/src/command.rs: the default of lifefs-ax `--timeout-ms` */
const AX_DEFAULT_TIMEOUT_MS = 2_000;

// Measured outside lifefs, or chosen.

/**
 * Slack's own delay from speech to a caption row. No lifefs constant bounds it; each report
 * records the measured delay, so this value follows the evidence: 3.4 to 4.9 s over the passes
 * of 2026-11-24, plus 1.1 s of margin. It also bounds the after-Stop check that no row arrives.
 */
const SLACK_CAPTION_DELAY_MS = 6_000;
/** Chosen: Slack draws the channel header after the deep link, and its window may need to come up
 * first. */
export const CHANNEL_SHOWN_MS = 10_000;
/** Chosen: Slack joins the huddle after its media setup. */
export const JOINED_MS = 10_000;
/** Measured: Slack 4.52 opens the preview window 2 to 3 s after the header press. Chosen with
 * margin; the wait ends as soon as its Start button shows. */
export const PREVIEW_MS = 8_000;
/** Chosen: the header button showed in the wait before, so one read finds it. */
export const START_PRESS_MS = 2_000;
/** Chosen: the caller saw the Leave button just before, so one read finds it. */
export const LEAVE_PRESS_MS = 2_000;
/** Chosen: the tray item stays in the menu bar while the dev app runs, so one read finds it. */
export const TRAY_OPEN_MS = 2_000;
/** Chosen: the open menu is on screen; closing it must not hold up the next try of the outer wait. */
export const MENU_CANCEL_MS = 500;
/** Chosen: Slack's audio menu opens at once; one walk of a Slack window reads it in under 1 s. */
export const MIC_MENU_MS = 3_000;
/** Chosen: Slack listed BlackHole 0.85 s after joining in one run and not yet in another; a few
 * menu reads cover it. */
export const MIC_LISTED_MS = 10_000;
/** Seen: the reader ended a left huddle 21 s after its window closed (3 missed discoveries). */
export const READER_IDLE_MS = 40_000;
/** Chosen: one press of the tray item; the outer wait gives the item time to show. */
export const TRAY_PRESS_MS = 1_000;
/** Chosen: the reader opens the Captions tab on its next poll after the huddle, and Slack then
 * shows the language header. */
export const CAPTIONS_ON_MS = 10_000;
/** Chosen: mc saves and closes its files on quit. */
export const MC_QUIT_MS = 20_000;
/** Chosen: mc opens its window and starts its capture. */
export const MC_START_MS = 20_000;
/** Chosen: open, df and SwitchAudioSource answer in well under a second; room for a busy Mac. */
export const MAC_TOOL_MS = 5_000;
/** Chosen: `say` returns when the sentence is spoken, and the longest sentence of the pass takes
 * about 4 s; room for the speech engine to load. */
export const SPEECH_MS = 20_000;
/** Chosen: room for lifefs-ax to start, finish the read under way at its own deadline, and print. */
export const AX_EXIT_MARGIN_MS = 2_000;
/** Chosen: pg_isready and the server's /health answer locally in well under a second. */
export const STACK_PROBE_MS = 5_000;
/** Chosen: a debug build starts, reads three privacy records and exits; room for a cold start. */
export const PRIVACY_RECORDS_MS = 10_000;
/** Chosen: pgrep reads the process table once and answers in milliseconds. */
export const PGREP_MS = 2_000;

// Built from the values above.

/** A huddle is seen after one discovery and one reader poll, and the row reaches the outbox. */
export const HUDDLE_SEEN_MS = WINDOW_DISCOVERY_MS * 2 + READER_POLL_MS;
/** A closed window ends the huddle after three missed discoveries. */
export const HUDDLE_END_SEEN_MS = WINDOW_DISCOVERY_MS * (WINDOW_CLOSE_MISSES + 1) + READER_POLL_MS;
/** A line in the outbox reaches the server after the drainer's idle wait. */
export const UPLOAD_MS = OUTBOX_IDLE_WAIT_MS * 2;
/** A caption row after speech: Slack's delay, then one reader poll. */
export const CAPTION_SEEN_MS = SLACK_CAPTION_DELAY_MS + READER_POLL_MS;
/** trust and app answer at once, and state stops at the tool's default deadline. */
export const AX_ONE_READ_MS = AX_DEFAULT_TIMEOUT_MS + AX_EXIT_MARGIN_MS;
/** The tray shows Stop recording after the desktop's next live-calls read. */
export const TRAY_ITEM_SHOWN_MS = LIVE_CALLS_READ_MS + READER_POLL_MS * 2;
