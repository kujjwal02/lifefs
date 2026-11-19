// What the worker keeps in chrome.storage.session for the popup. The popup reads these keys and
// parses them; the worker is their only writer.
import { z } from "zod";

export const LINK_KEY = "link";
export const APPEARANCE_KEY = "appearance";
export const ERROR_KINDS_KEY = "error_kinds";
export const DEBUG_MODE_KEY = "debugModeUntil";

/** The kinds of fault the debug report lists. A kind, a time and ids only: never text. */
export const errorKindSchema = z.enum([
  "native_connect_failed",
  "native_port_closed",
  "app_unavailable",
  "event_rejected",
  "session_book_invalid",
  "storage_write_failed",
  // An event came with a number past the next one: the events between are lost (seq is the
  // first missing number).
  "seq_gap",
  // An event came for a session the worker had already ended, and was dropped.
  "event_after_end",
]);
export type ErrorKind = z.infer<typeof errorKindSchema>;

export const errorRecordSchema = z.object({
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
