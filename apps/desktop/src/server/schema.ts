// Replies of the server routes the desktop reads that openapi.json does not have yet. Each one is
// parsed with Zod at the edge, so a server change fails loudly here, not as a blank row.
// When a route lands in openapi.json, its schema here gives way to the generated type.
import { z } from "zod";

const timestamp = z.iso.datetime({ offset: true });

/** The sources lifefs reads, as `SourceKind` serialises them (kebab-case). */
export const sourceKind = z.enum([
  "meet",
  "slack-huddle",
  "google-calendar",
  "mc-legacy",
  "call-audio",
]);
export type SourceKind = z.infer<typeof sourceKind>;

/** Where a live call is: the server's `CallStatus` without `ended`. */
export const liveCallStatus = z.discriminatedUnion("state", [
  z.strictObject({ state: z.literal("detected"), last_heard_at: timestamp }),
  z.strictObject({ state: z.literal("recording"), last_heard_at: timestamp }),
  z.strictObject({ state: z.literal("paused"), last_heard_at: timestamp }),
]);

/** The server's `CallView` from `GET /calls/live`. */
export const liveCall = z.strictObject({
  id: z.string().min(1),
  source: sourceKind,
  /** The Meet title or the huddle channel; null when the source gave none. */
  title: z.string().nullable(),
  status: liveCallStatus,
  started_at: timestamp,
  updated_at: timestamp,
  /** The capture session linked to the call last. */
  session_id: z.string().min(1),
  /** Every capture session still attached to the call. The tray's Stop relays to each. */
  session_ids: z.array(z.string().min(1)),
  observation_count: z.int().nonnegative(),
});
export type LiveCall = z.infer<typeof liveCall>;

export const noteState = z.discriminatedUnion("state", [
  z.strictObject({ state: z.literal("ready"), path: z.string() }),
  z.strictObject({ state: z.literal("writing") }),
  z.strictObject({ state: z.literal("too_short") }),
  z.strictObject({ state: z.literal("summary_failed"), path: z.string(), job_id: z.string() }),
  z.strictObject({ state: z.literal("note_failed"), job_id: z.string() }),
  /** The person cancelled a job of the note. `job_id` is the cancelled job Retry queues again. */
  z.strictObject({ state: z.literal("cancelled"), job_id: z.string() }),
]);
export type NoteState = z.infer<typeof noteState>;

export const recentNote = z.strictObject({
  meeting_id: z.string().min(1),
  title: z.string(),
  ended_at: timestamp,
  note: noteState,
});
export type RecentNote = z.infer<typeof recentNote>;

export const sourceConnection = z.enum(["needs_auth", "healthy", "degraded", "paused"]);
export type SourceConnection = z.infer<typeof sourceConnection>;

export const sourceHealth = z.strictObject({
  source: sourceKind,
  connection: sourceConnection,
  last_synced_at: timestamp.nullable(),
});
export type SourceHealth = z.infer<typeof sourceHealth>;

/** The notes settings, with the folder resolved to an absolute path by the server. */
export const notesSettings = z.strictObject({
  folder: z.string().min(1),
  file_name: z.literal("YYYY/MM/yyyy-mm-dd-hhmm-<title>.md"),
});
export type NotesSettings = z.infer<typeof notesSettings>;

/** The runner that writes summaries, as `AgentRunner` reports it. */
export const agentHealth = z.strictObject({
  runner: z.string().min(1),
  status: z.enum(["ready", "signed_out", "missing", "failing", "checking"]),
  checked_at: timestamp,
});
export type AgentHealth = z.infer<typeof agentHealth>;

export const liveCalls = z.array(liveCall);
export const sourcesHealth = z.array(sourceHealth);
