// Messages from the desktop app over native messaging, in meeting-capture's shapes with lifefs's
// product strings, plus `appearance`. Parsed at the edge; an unknown type is ignored.
import { z } from "zod";
import type { Appearance } from "../gen/Appearance";
import type { HostMessage } from "../gen/HostMessage";
import type { MeetCallStatus } from "../gen/MeetCallStatus";
import type { MeetSettings } from "../gen/MeetSettings";
import type { ProblemStatus } from "../gen/ProblemStatus";
import type { RejectionReason } from "../gen/RejectionReason";

export type { Appearance };
export const appearanceSchema = z.enum(["system", "light", "dark"]) satisfies z.ZodType<Appearance>;

export type { RejectionReason };
const rejectionReasonSchema = z.enum([
  "declined",
  "unjudged",
  "stopped",
  "invalid",
]) satisfies z.ZodType<RejectionReason>;

/** The desktop settings the tab and the popup act on. The worker stores them, and the tab and
 * the popup read them. The worker checks `time_zone` once, as it stores them. */
export const meetSettingsSchema = z.object({
  hide_captions: z.boolean(),
  time_zone: z.string(),
}) satisfies z.ZodType<MeetSettings>;

/** The first answer to a hello, read before the full schema: a host on another protocol may
 * send a `welcome` or `protocol_mismatch` with fields this build does not know or lacks, and its
 * version must still read. Each field here is one every protocol version sends. */
export const hostGreetingSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("welcome"), protocol: z.number() }),
  z.object({
    type: z.literal("protocol_mismatch"),
    host_protocol: z.number(),
    // Sent from protocol 9 on; a host before it leaves it out.
    folder_version: z.string().nullable().optional(),
  }),
]);

/** `Super`, when `Sub` is assignable to it; a compile error otherwise. */
type Within<Sub extends Super, Super> = Sub extends Super ? Super : never;

const problemStatusSchema = z.object({
  reason: z.string(),
  reason_text: z.string(),
  // Checked at entry so a bad time cannot sort or show as NaN in the popup.
  at: z.iso.datetime({ offset: true }),
  at_label: z.string(),
}) satisfies z.ZodType<ProblemStatus>;

/** One open Meet call as the desktop app reports it: the app's view of its state and problems.
 * `state` is the call's caption state only: "problem" means captions fail, while audio and tab
 * video may still record. `reason_text` is the detectors' text for the problem, else a phrase for the state. */
const callStatusSchema = z.object({
  session_ids: z.array(z.string()),
  call_id: z.string(),
  title: z.string().nullable(),
  state: z.enum(["waiting", "recording", "problem", "stopped"]),
  reason: z.string().nullable(),
  reason_text: z.string(),
  started_at: z.string(),
  started_at_label: z.string(),
  recording_since_label: z.string().nullable(),
  caption_count: z.number(),
  last_caption_at: z.string().nullable(),
  caption_source: z.enum(["channel", "dom", "none"]).nullable(),
  problems: z.array(problemStatusSchema),
  is_video_wanted: z.boolean(),
});
// The host's `MeetCallStatus` passes the schema, or this fails to compile.
export type CallStatus = Within<MeetCallStatus, z.infer<typeof callStatusSchema>>;

/** The last `call_status` and when the worker stored it, so a stopped worker still knows how old
 * the app's last word is. */
export const storedCallStatusSchema = z.object({
  at_ms: z.number(),
  calls: z.array(callStatusSchema),
});
export type StoredCallStatus = z.infer<typeof storedCallStatusSchema>;

export const appMessageSchema = z.discriminatedUnion("type", [
  z.object({
    type: z.literal("welcome"),
    protocol: z.number(),
    app_version: z.string(),
    folder_version: z.string().nullable(),
    open_sessions: z.array(z.string()),
    settings: meetSettingsSchema,
  }),
  // seq counts one session's events, so the pair (session_id, seq) names the event.
  z.object({ type: z.literal("ack"), session_id: z.string(), seq: z.number() }),
  // The host did not store the event, so the worker drops it instead of resending it.
  z.object({
    type: z.literal("rejected"),
    session_id: z.string(),
    seq: z.number(),
    reason: rejectionReasonSchema,
  }),
  // The host refused this extension's protocol version and ends the port.
  z.object({
    type: z.literal("protocol_mismatch"),
    host_protocol: z.number(),
    app_version: z.string(),
    folder_version: z.string().nullable(),
  }),
  z.object({ type: z.literal("pong") }),
  z.object({ type: z.literal("settings"), settings: meetSettingsSchema }),
  z.object({ type: z.literal("debug_mode"), until: z.string().nullable() }),
  z.object({ type: z.literal("snapshot_request"), session_ids: z.array(z.string()) }),
  z.object({ type: z.literal("app_unavailable") }),
  z.object({ type: z.literal("appearance"), appearance: appearanceSchema }),
  // The user pressed Stop on the call in the desktop app. A new host sends a request again until
  // the worker confirms its id, so the worker applies each id once.
  z.object({ type: z.literal("stop_session"), session_id: z.string(), request_id: z.number() }),
  // The user pressed Resume on a call the desktop app stopped. Sent again by a new host until the
  // worker confirms its id, so the worker applies each id once.
  z.object({ type: z.literal("resume_session"), session_id: z.string(), request_id: z.number() }),
  // The open calls as the app sees them. The host repeats it every 5 s while a call wants video.
  z.object({ type: z.literal("call_status"), calls: z.array(callStatusSchema) }),
]);
// Every message the Rust host can send passes the schema above, or this fails to compile.
export type AppMessage = Within<HostMessage, z.infer<typeof appMessageSchema>>;

/** The native link as the popup and the toolbar show it. */
export const linkStatusSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("connecting") }),
  z.object({
    kind: z.literal("connected"),
    app_version: z.string(),
    /** When the app last acked an event, or when it connected. */
    last_ack_ms: z.number(),
  }),
  z.object({ kind: z.literal("not_reachable"), since_ms: z.number() }),
  /** The app and the extension speak other protocol versions, so neither sends the other a frame. */
  z.object({
    kind: z.literal("protocol_mismatch"),
    host_protocol: z.number(),
    extension_protocol: z.number(),
  }),
]);
export type LinkStatus = z.infer<typeof linkStatusSchema>;
