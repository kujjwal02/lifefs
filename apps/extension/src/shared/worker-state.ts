// What the worker keeps in chrome.storage.session for the popup. The popup reads these keys and
// parses them; the worker is their only writer.
import { z } from "zod";

export const LINK_KEY = "link";
export const APPEARANCE_KEY = "appearance";
/** The app's last `call_status`, as `storedCallStatusSchema` reads it. */
export const CALL_STATUS_KEY = "call_status";
/** The desktop settings the tab and the popup act on, in local storage, as the host last sent
 * them and the worker checked them. */
export const MEET_SETTINGS_KEY = "settings";
export const ERROR_KINDS_KEY = "error_kinds";
export const DEBUG_MODE_KEY = "debugModeUntil";
/** The worker's one tab video capture, as `tabCaptureSchema` reads it. */
export const VIDEO_CAPTURE_KEY = "video_capture";

/** The kinds of fault the debug report lists. A kind, a time and ids only: never text. */
const errorKindSchema = z.enum([
  "native_connect_failed",
  "native_port_closed",
  "app_unavailable",
  "native_protocol_mismatch",
  "event_rejected",
  "session_book_invalid",
  "storage_write_failed",
  // An event came with a number past the next one: the events between are lost (seq is the
  // first missing number).
  "seq_gap",
  // An event message was over 1 MB, so the worker did not queue it (seq is its number).
  "event_oversized",
  // The app sent a time zone this browser does not know; the popup shows UTC.
  "time_zone_unknown",
]);
export type ErrorKind = z.infer<typeof errorKindSchema>;

const errorRecordSchema = z.object({
  kind: errorKindSchema,
  at_ms: z.number(),
  session_id: z.string().optional(),
  seq: z.number().optional(),
});
export type ErrorRecord = z.infer<typeof errorRecordSchema>;

export const errorRecordsSchema = z.array(errorRecordSchema);

/** The popup's requests to the worker over its port. */
export const popupToWorkerSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("stop_recording"), tab_id: z.number() }),
  z.object({ type: z.literal("resume_recording"), tab_id: z.number() }),
]);
export type PopupToWorker = z.infer<typeof popupToWorkerSchema>;

/** The chrome.storage.session value at `key`, or undefined when it is missing or does not parse. */
export async function readSessionValue<T>(
  key: string,
  schema: z.ZodType<T>,
): Promise<T | undefined> {
  const stored = await chrome.storage.session.get(key);
  const parsed = schema.safeParse(stored[key]);
  return parsed.success ? parsed.data : undefined;
}
