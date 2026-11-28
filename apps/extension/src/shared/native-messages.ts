// Messages from the desktop app over native messaging, in meeting-capture's shapes with lifefs's
// product strings, plus `appearance`. Parsed at the edge; an unknown type is ignored.
import { z } from "zod";
import type { Appearance } from "../gen/Appearance";
import type { HostMessage } from "../gen/HostMessage";
import type { MeetSettings } from "../gen/MeetSettings";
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
]);
/** `Super`, when `Sub` is assignable to it; a compile error otherwise. */
type Within<Sub extends Super, Super> = Sub extends Super ? Super : never;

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
