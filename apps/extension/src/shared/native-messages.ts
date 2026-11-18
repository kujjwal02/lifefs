// Messages from the desktop app over native messaging, in meeting-capture's shapes with lifefs's
// product strings, plus `appearance`. Parsed at the edge; an unknown type is ignored.
import { z } from "zod";

export const appearanceSchema = z.enum(["system", "light", "dark"]);
export type Appearance = z.infer<typeof appearanceSchema>;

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
  // seq counts one session's events. The host's ack names only the seq today; the worker then
  // removes the event only when one session holds that seq. session_id is requested in the
  // extension handoff.
  z.object({ type: z.literal("ack"), session_id: z.string().optional(), seq: z.number() }),
  // The event can never be stored, so the worker drops it instead of resending it.
  z.object({
    type: z.literal("rejected"),
    session_id: z.string().optional(),
    seq: z.number(),
    reason: z.string(),
  }),
  z.object({ type: z.literal("pong") }),
  z.object({ type: z.literal("settings"), settings: appSettingsSchema }),
  z.object({ type: z.literal("debug_mode"), until: z.string().nullable() }),
  z.object({ type: z.literal("snapshot_request"), session_ids: z.array(z.string()) }),
  z.object({ type: z.literal("app_unavailable") }),
  z.object({ type: z.literal("appearance"), appearance: appearanceSchema }),
]);
export type AppMessage = z.infer<typeof appMessageSchema>;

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
]);
export type LinkStatus = z.infer<typeof linkStatusSchema>;
