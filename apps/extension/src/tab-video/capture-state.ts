// The offscreen document's one running capture: the tab stream, its encoder and the part and
// fragment being filled. The fields change in place because the encoder calls back between awaits.
import type { FragmentCodec } from "../gen/FragmentCodec";
import type { OffscreenToWorker } from "./offscreen-messages";

export type Slot<T> = { readonly kind: "empty" } | { readonly kind: "held"; readonly value: T };
export const EMPTY = { kind: "empty" } as const;
export function held<T>(value: T): Slot<T> {
  return { kind: "held", value };
}

/** `stopping` sends what the encoder holds; `torn_down` released the stream and sends nothing. */
export type CapturePhase = "running" | "stopping" | "torn_down";

export interface OpenEncoder {
  readonly encoder: VideoEncoder;
  readonly config: VideoEncoderConfig;
  readonly codec: FragmentCodec;
}

/** A run of frames of one size on one clock offset. Each part has its own init segment. */
export interface Part {
  readonly number: number;
  /** Fixed for the part: frames inside it are placed by monotonic time only. */
  readonly clockOffsetMs: number;
  readonly firstArrivalMonoMs: number;
  readonly firstTimestampUs: number;
  readonly widthPx: number;
  readonly heightPx: number;
  initBase64: Slot<string>;
  /** A part must start on a keyframe so it decodes on its own. */
  firstKey: "owed" | "requested";
}

export interface EncodedSample {
  readonly bytes: Uint8Array;
  readonly timestampUs: number;
  readonly isKey: boolean;
}

export interface Capture {
  readonly sessionId: string;
  /** The call key of the call folder the host writes into. */
  readonly meetingCode: string;
  readonly captureId: string;
  readonly stream: MediaStream;
  readonly videoTrack: MediaStreamTrack;
  /** The tab's audio played back, because tab capture mutes the tab for the user. */
  readonly playback: Slot<AudioContext>;
  phase: CapturePhase;
  reader: Slot<ReadableStreamDefaultReader<VideoFrame>>;
  readingDone: Promise<void>;
  encoder: Slot<OpenEncoder>;
  /** The encoder's last decoder description, for the next part's init segment. */
  description: Slot<Uint8Array>;
  part: Slot<Part>;
  partCount: number;
  openFragment: Slot<EncodedSample[]>;
  fragmentIndex: number;
  /** The last index sent; an oversized fragment takes an index but is not sent. */
  lastSentIndex: number;
  lastKeyRequestUs: number;
  skippedFrameCount: number;
  droppedFragmentCount: number;
}

// UTC minus the monotonic clock. performance.now() stops while the Mac sleeps and Date.now() does
// not, so this grows by the sleep's length; it also moves when the wall clock is set.
export function clockOffsetMs(): number {
  return Date.now() - performance.now();
}

export function tellWorker(message: OffscreenToWorker): void {
  chrome.runtime.sendMessage(message).catch(() => undefined);
}

export function tellState(
  current: Capture,
  state: "capturing" | "stopped" | "failed",
  detail: string | null,
): void {
  tellWorker({
    target: "worker",
    type: "capture_state",
    session_id: current.sessionId,
    capture_id: current.captureId,
    state,
    detail,
  });
}
