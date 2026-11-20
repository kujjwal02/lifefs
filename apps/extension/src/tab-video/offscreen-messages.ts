// The messages between the worker and the offscreen document that records the Meet tab.
// Offscreen documents have only chrome.runtime messaging, which JSON-serialises, so video bytes
// travel as base64.
import { z } from "zod";

// As scripts/build.ts places the page in the built extension.
export const OFFSCREEN_PATH = "tab-video/offscreen.html";

/** Why the worker stops a capture. After `tab_gone` the last frames may show another page. */
export type StopReason = "not_wanted" | "tab_gone";

export type WorkerToOffscreen =
  | {
      readonly target: "offscreen";
      readonly type: "start";
      readonly stream_id: string;
      readonly session_id: string;
      readonly meeting_code: string;
      readonly capture_id: string;
    }
  | { readonly target: "offscreen"; readonly type: "stop"; readonly reason: StopReason }
  | { readonly target: "offscreen"; readonly type: "status" };

export const workerToOffscreenSchema = z.discriminatedUnion("type", [
  z.object({
    target: z.literal("offscreen"),
    type: z.literal("start"),
    stream_id: z.string(),
    session_id: z.string(),
    meeting_code: z.string(),
    capture_id: z.string(),
  }),
  z.object({
    target: z.literal("offscreen"),
    type: z.literal("stop"),
    reason: z.enum(["not_wanted", "tab_gone"]),
  }),
  z.object({ target: z.literal("offscreen"), type: z.literal("status") }),
]) satisfies z.ZodType<WorkerToOffscreen>;

export const startReplySchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("started") }),
  z.object({ kind: z.literal("refused"), error: z.string() }),
]);
export type StartReply = z.infer<typeof startReplySchema>;

export const statusReplySchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("idle") }),
  z.object({ kind: z.literal("capturing"), capture_id: z.string(), session_id: z.string() }),
]);
export type StatusReply = z.infer<typeof statusReplySchema>;

const fragmentSchema = z.object({
  session_id: z.string(),
  meeting_code: z.string(),
  capture_id: z.string(),
  part: z.number(),
  codec: z.enum(["hevc", "h264"]),
  width_px: z.number(),
  height_px: z.number(),
  init_base64: z.string(),
  index: z.number(),
  first_frame_utc_ms: z.number(),
  duration_ms: z.number(),
  frame_count: z.number(),
  part_clock_offset_ms: z.number().nullable(),
  clock_offset_ms: z.number().nullable(),
  playback_latency_ms: z.number().nullable(),
  playback_base_latency_ms: z.number().nullable(),
  bytes_base64: z.string(),
});
/**
 * A fragment as the offscreen document sends it, with the meeting code its start named, so the
 * worker forwards it at once and never behind the state that ends its capture.
 */
export type OffscreenFragment = z.infer<typeof fragmentSchema>;

export const offscreenToWorkerSchema = z.discriminatedUnion("type", [
  z.object({
    target: z.literal("worker"),
    type: z.literal("video_fragment"),
    fragment: fragmentSchema,
  }),
  z.object({
    target: z.literal("worker"),
    type: z.literal("capture_state"),
    session_id: z.string(),
    capture_id: z.string(),
    state: z.enum(["capturing", "stopped", "failed"]),
    detail: z.string().nullable(),
  }),
]);
export type OffscreenToWorker = z.infer<typeof offscreenToWorkerSchema>;
