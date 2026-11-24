// Every deadline of the live pass comes from a lifefs constant. Each value names the Rust constant
// it mirrors, so a change there is found here with one grep.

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

/**
 * Slack's own delay from speech to a caption row. No lifefs constant bounds it; each report
 * records the measured delay, so this value follows the evidence: 3.4 to 4.9 s over the passes
 * of 2026-11-24, plus 1.1 s of margin. It also bounds the after-Stop check that no row arrives.
 */
const SLACK_CAPTION_DELAY_MS = 6_000;

/** A huddle is seen after one discovery and one reader poll, and the row reaches the outbox. */
export const HUDDLE_SEEN_MS = WINDOW_DISCOVERY_MS * 2 + READER_POLL_MS;
/** A closed window ends the huddle after three missed discoveries. */
export const HUDDLE_END_SEEN_MS = WINDOW_DISCOVERY_MS * (WINDOW_CLOSE_MISSES + 1) + READER_POLL_MS;
/** A line in the outbox reaches the server after the drainer's idle wait. */
export const UPLOAD_MS = OUTBOX_IDLE_WAIT_MS * 2;
/** A caption row after speech: Slack's delay, then one reader poll. */
export const CAPTION_SEEN_MS = SLACK_CAPTION_DELAY_MS + READER_POLL_MS;
/** The tray shows Stop recording after the desktop's next live-calls read. */
export const TRAY_ITEM_SHOWN_MS = LIVE_CALLS_READ_MS + READER_POLL_MS * 2;
