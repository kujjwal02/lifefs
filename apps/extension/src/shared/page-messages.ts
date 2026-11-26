// Messages between the page hook (Meet page, MAIN world) and the content script. They cross as
// JSON strings in CustomEvents, which any script on the page can also dispatch, so each side
// parses what it receives with these schemas.
import { z } from "zod";
import { CONTENT_EVENT, PAGE_EVENT } from "./names";

const lineSource = z.enum(["channel", "dom"]);

const captionReadingSchema = z.object({
  kind: z.literal("caption"),
  atMs: z.number(),
  deviceId: z.string(),
  utteranceId: z.string(),
  version: z.number(),
  speaker: z.string(),
  text: z.string(),
  source: lineSource,
});

const chatReadingSchema = z.object({
  kind: z.literal("chat"),
  atMs: z.number(),
  messageId: z.string(),
  deviceId: z.string(),
  sender: z.string(),
  text: z.string(),
  source: lineSource,
});

const rosterReadingSchema = z.object({
  kind: z.literal("roster"),
  atMs: z.number(),
  participants: z.array(z.object({ deviceId: z.string(), name: z.string(), isSelf: z.boolean() })),
});

const readingSchema = z.discriminatedUnion("kind", [
  captionReadingSchema,
  chatReadingSchema,
  rosterReadingSchema,
]);
export type Reading = z.infer<typeof readingSchema>;

export const readLabel = z.enum(["captions", "captions_v2", "collections", "meet_messages"]);
export type ReadLabel = z.infer<typeof readLabel>;

const noticeSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("frame_failed"),
    channel: readLabel,
    at_ms: z.number(),
    reason: z.string(),
    skeleton: z.string(),
    byte_length: z.number(),
    bytes_base64: z.string().nullable(),
  }),
  z.object({
    kind: z.literal("parse_gap"),
    channel: readLabel,
    consecutive: z.number(),
    parse_failures: z.number(),
    detail: z.string(),
  }),
  z.object({ kind: z.literal("self_removed"), at: z.string() }),
]);
export type Notice = z.infer<typeof noticeSchema>;

const attributeValue = z.union([z.string(), z.number(), z.boolean()]);
export const telemetryEventSchema = z.object({
  at_ms: z.number(),
  name: z.string(),
  attributes: z.record(z.string(), attributeValue),
});
export type TelemetryEvent = z.infer<typeof telemetryEventSchema>;
export type TelemetryAttributes = TelemetryEvent["attributes"];

export const channelCountsSchema = z.object({
  label: z.string(),
  id: z.number(),
  serial: z.number(),
  is_own: z.boolean(),
  started_at_ms: z.number(),
  raw: z.number(),
  parsed: z.number(),
  control: z.number(),
  rejected: z.number(),
  acks: z.number(),
});
export type ChannelCounts = z.infer<typeof channelCountsSchema>;

export const rawFrameSchema = z.object({
  channel: z.string(),
  channel_id: z.number().nullable(),
  is_own: z.boolean(),
  at_ms: z.number(),
  byte_length: z.number(),
  bytes_base64: z.string(),
});
export type RawFrame = z.infer<typeof rawFrameSchema>;

const pageTelemetrySchema = z.object({
  t: z.literal("telemetry"),
  at_ms: z.number(),
  channels: z.array(channelCountsSchema),
  events: z.array(telemetryEventSchema),
  frames: z.array(rawFrameSchema),
});
export type PageTelemetry = z.infer<typeof pageTelemetrySchema>;

/**
 * The peer connection that carries the meeting, as the hook sees it. "closed" is Meet's own
 * `close()`: Meet left the call. "failed" is a lost network, which Meet may still recover from.
 */
const meetingConnectionSchema = z.enum(["none", "live", "closed", "failed"]);
export type MeetingConnection = z.infer<typeof meetingConnectionSchema>;

export const pageMessageSchema = z.discriminatedUnion("t", [
  z.object({
    t: z.literal("hook_state"),
    installed: z.boolean(),
    caption_channels_opened_at: z.number().nullable(),
    // A hook from before an extension update stays in the page and sends no such field.
    meeting_connection: meetingConnectionSchema.default("none"),
  }),
  z.object({ t: z.literal("reading"), reading: readingSchema }),
  z.object({ t: z.literal("notice"), notice: noticeSchema }),
  // Channel states and frame counters, no frame content. The app stores it as it is.
  z.object({ t: z.literal("page_snapshot"), page: z.record(z.string(), z.unknown()) }),
  pageTelemetrySchema,
  z.object({ t: z.literal("caption_channel_failed"), label: z.string(), error: z.string() }),
]);
export type PageMessage = z.infer<typeof pageMessageSchema>;

export const contentCommandSchema = z.discriminatedUnion("t", [
  z.object({ t: z.literal("listen") }),
  z.object({ t: z.literal("snapshot") }),
  z.object({ t: z.literal("debug_mode"), until_ms: z.number() }),
  z.object({ t: z.literal("reopen_caption_channels") }),
]);
export type ContentCommand = z.infer<typeof contentCommandSchema>;

/** Parses a CustomEvent's JSON detail with the schema, or returns undefined. */
export function parseDetail<T>(event: Event, schema: z.ZodType<T>): T | undefined {
  if (!(event instanceof CustomEvent) || typeof event.detail !== "string") return undefined;
  let json: unknown;
  try {
    json = JSON.parse(event.detail);
  } catch {
    return undefined;
  }
  const parsed = schema.safeParse(json);
  return parsed.success ? parsed.data : undefined;
}

export function postToContent(message: PageMessage): void {
  document.dispatchEvent(new CustomEvent(PAGE_EVENT, { detail: JSON.stringify(message) }));
}

export function postToPage(command: ContentCommand): void {
  document.dispatchEvent(new CustomEvent(CONTENT_EVENT, { detail: JSON.stringify(command) }));
}
