// Messages between a Meet tab's content script, the service worker and the popup. Each receiver
// parses with these schemas: a port carries plain JSON, and storage hands back what was stored.
import { z } from "zod";
import type { CallEvent } from "./call-events";
import { channelCountsSchema, rawFrameSchema, telemetryEventSchema } from "./page-messages";

const lineSource = z.enum(["channel", "dom"]);
const captionSource = z.enum(["none", "channel", "dom"]);

export const callEventSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("call_started"),
    at: z.string(),
    platform: z.literal("meet"),
    meeting_code: z.string(),
    title: z.string(),
    tab_id: z.number().nullable(),
  }),
  z.object({
    kind: z.literal("call_ended"),
    at: z.string(),
    reason: z.enum(["left", "kicked", "tab_closed", "page_unload", "stopped"]),
  }),
  z.object({
    kind: z.literal("caption"),
    at: z.string(),
    device_id: z.string(),
    utterance_id: z.string(),
    version: z.number(),
    speaker: z.string(),
    text: z.string(),
    source: lineSource,
  }),
  z.object({
    kind: z.literal("chat"),
    at: z.string(),
    message_id: z.string(),
    device_id: z.string().exactOptional(),
    sender: z.string(),
    text: z.string(),
    source: lineSource,
  }),
  z.object({
    kind: z.literal("roster"),
    at: z.string(),
    participants: z.array(
      z.object({ device_id: z.string(), name: z.string(), is_self: z.boolean() }),
    ),
  }),
  z.object({
    kind: z.literal("health"),
    at: z.string(),
    source: captionSource,
    captions_on: z.boolean(),
    caption_box_shown: z.boolean(),
    captions_unavailable: z.boolean(),
    caption_frames_failing: z.boolean(),
    parse_failures: z.number(),
    detail: z.string().nullable().exactOptional(),
  }),
  z.object({ kind: z.literal("heartbeat"), at: z.string() }),
  z.object({ kind: z.literal("recording_stopped"), at: z.string() }),
  z.object({ kind: z.literal("recording_resumed"), at: z.string() }),
]) satisfies z.ZodType<CallEvent>;

const sessionId = z.string().regex(/^[A-Za-z0-9-]{1,64}$/);

/**
 * Why a call has no captions and lifefs cannot fix it. "no_captions": lifefs could not turn
 * captions on (decision 92). "captions_refused": Meet refuses captions in this call.
 * "frames_failing": caption frames arrive and do not decode.
 */
const captionProblemSchema = z.enum(["no_captions", "captions_refused", "frames_failing"]);
export type CaptionProblem = z.infer<typeof captionProblemSchema>;

/** What a tab's caption readers do, as the toolbar badge and the popup show it. */
export const captionLookSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("flowing") }),
  z.object({ kind: z.literal("waiting") }),
  z.object({ kind: z.literal("problem"), problem: captionProblemSchema }),
]);
export type CaptionLook = z.infer<typeof captionLookSchema>;

export const eventMessageSchema = z.object({
  type: z.literal("event"),
  session_id: sessionId,
  /** The session's event number, from 1. It becomes the event's seq. */
  n: z.number().int().positive(),
  event: callEventSchema,
});

export const tabToWorkerSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("resume"), session_id: sessionId }),
  eventMessageSchema,
  z.object({ type: z.literal("ping") }),
  // Posted on `pagehide`: the page unloads (reload, navigation, close). A crash posts nothing.
  // `call_seen_at_ms` is when the page last showed the call: when its call controls vanished, or
  // the unload when they still showed.
  z.object({ type: z.literal("unloading"), session_id: sessionId, call_seen_at_ms: z.number() }),
  z.object({
    type: z.literal("telemetry"),
    session_id: sessionId,
    at_ms: z.number(),
    channels: z.array(channelCountsSchema),
    events: z.array(telemetryEventSchema),
    frames: z.array(rawFrameSchema),
  }),
  z.object({
    type: z.literal("frame_failed"),
    session_id: sessionId,
    channel: z.string(),
    at: z.string(),
    reason: z.string(),
    skeleton: z.string(),
    byte_length: z.number(),
    bytes_base64: z.string().nullable(),
  }),
  z.object({
    type: z.literal("page_snapshot"),
    session_id: sessionId,
    snapshot: z.record(z.string(), z.unknown()),
  }),
  // Posted when the look changes and with each keepalive. Never queued: the next one corrects it.
  z.object({ type: z.literal("caption_look"), session_id: sessionId, look: captionLookSchema }),
]);
export type TabToWorker = z.infer<typeof tabToWorkerSchema>;
export type EventMessage = z.infer<typeof eventMessageSchema>;
export type TabTelemetry = Extract<TabToWorker, { type: "telemetry" }>;

/**
 * Whether a tab sends content. "stopped" is the user's Stop. "declined" is the host's refusal of a
 * call that started while Meet was paused. "unjudged" is the host's refusal of a call whose start
 * it never saw. After either refusal the tab sends nothing more for that session.
 */
const captureSchema = z.enum(["capturing", "stopped", "declined", "unjudged"]);
export type Capture = z.infer<typeof captureSchema>;

/** Whether the host refused the session for its whole life, so the tab sends none of it. */
export function isRefused(capture: Capture): boolean {
  switch (capture) {
    case "capturing":
    case "stopped":
      return false;
    case "declined":
    case "unjudged":
      return true;
  }
}

export const workerToTabSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("stored"), session_id: z.string(), n: z.number() }),
  z.object({ type: z.literal("session_ended"), session_id: z.string() }),
  z.object({
    type: z.literal("recording_state"),
    session_id: z.string(),
    capture: captureSchema,
  }),
  // Stop, Resume, or the host's refusal. A Stop or Resume is recorded as an event with the tab's
  // next number; a refusal is not, since the host refuses every event of the session. `at_ms` is
  // when the change happened, which the line carries: a Stop pressed while the page reloaded
  // reaches the tab only when it is back.
  z.object({
    type: z.literal("recording_changed"),
    session_id: z.string(),
    capture: captureSchema,
    at_ms: z.number(),
  }),
  z.object({ type: z.literal("snapshot_request"), session_id: z.string() }),
  z.object({ type: z.literal("debug_mode"), until_ms: z.number() }),
  z.object({ type: z.literal("app_connected") }),
]);
export type WorkerToTab = z.infer<typeof workerToTabSchema>;

/** What the tab's caption readers are doing, for the popup. */
const captionStatusSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("capturing"), source: lineSource }),
  z.object({
    kind: z.literal("waiting"),
    /** Presses of Meet's captions control on the current caption channels. */
    presses: z.number(),
    max_presses: z.number(),
    /** Since the caption channels opened, or the call began. */
    waiting_since_ms: z.number(),
  }),
]);
export type CaptionStatus = z.infer<typeof captionStatusSchema>;

/** The content script's answer to the popup's `get_status`. */
export const tabStatusSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("no_call") }),
  z.object({
    kind: z.literal("in_call"),
    session_id: z.string(),
    meeting_code: z.string(),
    title: z.string(),
    started_ms: z.number(),
    capture: captureSchema,
    captions: captionStatusSchema,
    caption_look: captionLookSchema,
    /** When the tab last sent a caption line of this call. Null before the first one. */
    last_caption_ms: z.number().nullable(),
    /** The caption problems of this call since the page loaded, oldest first. No text. */
    caption_problems: z.array(z.object({ at_ms: z.number(), problem: captionProblemSchema })),
    caption_lines: z.number(),
    chat_lines: z.number(),
    people: z.number(),
    /** Caption channel state and press counts, for the debug report. No text. */
    caption_source: z.record(z.string(), z.unknown()),
  }),
]);
export type TabStatus = z.infer<typeof tabStatusSchema>;

export const popupToTabSchema = z.object({ type: z.literal("get_status") });
