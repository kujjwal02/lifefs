// Messages from the desktop app over native messaging, in meeting-capture's shapes with lifefs's
// product strings, plus `appearance`. Parsed at the edge; an unknown type is ignored.
import { z } from "zod";
import type { Appearance } from "../gen/Appearance";
import type { HostMessage } from "../gen/HostMessage";

export type { Appearance };
export const appearanceSchema = z.enum(["system", "light", "dark"]) satisfies z.ZodType<Appearance>;

export const appSettingsSchema = z.object({ hide_captions: z.boolean() });

export const appMessageSchema = z.discriminatedUnion("type", [
  z.object({
    type: z.literal("welcome"),
    protocol: z.number(),
    app_version: z.string(),
    folder_version: z.string().nullable().optional(),
    open_sessions: z.array(z.string()).optional(),
    settings: appSettingsSchema.optional(),
  }),
  // seq counts one session's events, so the pair (session_id, seq) names the event.
  z.object({ type: z.literal("ack"), session_id: z.string(), seq: z.number() }),
  // The event can never be stored, so the worker drops it instead of resending it.
  z.object({
    type: z.literal("rejected"),
    session_id: z.string(),
    seq: z.number(),
    reason: z.string(),
  }),
  // The host refused this extension's protocol version and ends the port.
  z.object({
    type: z.literal("protocol_mismatch"),
    host_protocol: z.number(),
    app_version: z.string(),
  }),
  z.object({ type: z.literal("pong") }),
  z.object({ type: z.literal("settings"), settings: appSettingsSchema }),
  z.object({ type: z.literal("debug_mode"), until: z.string().nullable() }),
  z.object({ type: z.literal("snapshot_request"), session_ids: z.array(z.string()) }),
  z.object({ type: z.literal("app_unavailable") }),
  z.object({ type: z.literal("appearance"), appearance: appearanceSchema }),
  // The user paused or resumed the Meet source in the desktop app.
  z.object({
    type: z.literal("call_status"),
    session_id: z.string(),
    state: z.enum(["paused", "recording"]),
  }),
  // The user pressed Stop on the call in the desktop app. A new host sends a request again until
  // the worker confirms its id, so the worker applies each id once.
  z.object({ type: z.literal("stop_session"), session_id: z.string(), request_id: z.number() }),
]);
export type AppMessage = z.infer<typeof appMessageSchema>;

/** Why the host refused an event: Meet is paused, or the event can never be stored. */
export type RejectionCause = "paused" | "invalid";

// The host words a pause refusal "paused" and every other refusal with its decode error.
export function rejectionCause(reason: string): RejectionCause {
  return reason === "paused" ? "paused" : "invalid";
}

// Compile-time check: every message the Rust host can send passes the schema above.
export const hostMessageParses = (message: HostMessage): AppMessage => message;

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
