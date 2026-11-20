// The offscreen capture's rules as pure steps: its lifecycle, and what each frame does to the part
// and the encoder. offscreen-capture.ts holds the stream, the encoder and the buffers, and runs
// the effects these steps name.

/** `stopping` sends what the encoder holds; `torn_down` released the stream and sends nothing. */
export type CapturePhase = "running" | "stopping" | "torn_down";

export type PhaseEvent =
  /** The worker no longer wants the capture, or the tab's video track ended. */
  | { readonly kind: "drain_wanted"; readonly cause: DrainCause }
  /** The tab left Meet: its last frames may show another page, so they are dropped. */
  | { readonly kind: "tab_gone" }
  | { readonly kind: "failed" }
  /** The encoder gave up its last frames and the open fragment went out. */
  | { readonly kind: "drained" };

export type DrainCause = "not_wanted" | "track_ended";

export type PhaseEffect =
  | { readonly kind: "none" }
  | { readonly kind: "drain"; readonly cause: DrainCause }
  /** Release the stream and the encoder. */
  | { readonly kind: "tear_down" };

const NONE: PhaseEffect = { kind: "none" };

export function stepPhase(
  phase: CapturePhase,
  event: PhaseEvent,
): { readonly phase: CapturePhase; readonly effect: PhaseEffect } {
  if (phase === "torn_down") return { phase, effect: NONE };
  switch (event.kind) {
    case "drain_wanted":
      return phase === "running"
        ? { phase: "stopping", effect: { kind: "drain", cause: event.cause } }
        : { phase, effect: NONE };
    case "tab_gone":
    case "failed":
    case "drained":
      return { phase: "torn_down", effect: { kind: "tear_down" } };
  }
}

/** A frame's clock readings and size, taken at its arrival, before any wait on the encoder. */
export interface FrameArrival {
  readonly monoMs: number;
  readonly clockOffsetMs: number;
  readonly timestampUs: number;
  readonly widthPx: number;
  readonly heightPx: number;
}

const CLOCK_STEP_LIMIT_MS = 1000;

/** What a frame changes before it is encoded. */
export type PartChange =
  | { readonly kind: "open_encoder" }
  /** A new frame size: the open part ends and the encoder takes the new size. */
  | { readonly kind: "resize" }
  /**
   * A sleep or a clock change. A sleep breaks the monotonic placement, so a new part starts
   * either way; the writer decides which offset the new part keeps.
   */
  | { readonly kind: "clock_step" }
  | { readonly kind: "none" };

export function partChange(
  encoderSize: { readonly widthPx: number; readonly heightPx: number } | undefined,
  partClockOffsetMs: number | undefined,
  arrival: FrameArrival,
): PartChange {
  if (encoderSize === undefined) return { kind: "open_encoder" };
  if (arrival.widthPx !== encoderSize.widthPx || arrival.heightPx !== encoderSize.heightPx) {
    return { kind: "resize" };
  }
  if (
    partClockOffsetMs !== undefined &&
    Math.abs(arrival.clockOffsetMs - partClockOffsetMs) > CLOCK_STEP_LIMIT_MS
  ) {
    return { kind: "clock_step" };
  }
  return { kind: "none" };
}

const KEYFRAME_INTERVAL_US = 2_000_000;
const MAX_ENCODE_QUEUE = 15;

export type FrameEncode =
  /** The encoder is behind, so the frame is dropped rather than queued. */
  { readonly kind: "skip" } | { readonly kind: "encode"; readonly isKey: boolean };

/** Whether to encode a frame, and as a keyframe: a part's first, then one every 2 s. */
export function frameEncode(
  encodeQueueSize: number,
  isFirstKeyOwed: boolean,
  lastKeyRequestUs: number,
  timestampUs: number,
): FrameEncode {
  if (encodeQueueSize >= MAX_ENCODE_QUEUE) return { kind: "skip" };
  const isKey = isFirstKeyOwed || timestampUs - lastKeyRequestUs >= KEYFRAME_INTERVAL_US;
  return { kind: "encode", isKey };
}
