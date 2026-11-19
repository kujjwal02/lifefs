// Opens the Meet tab's stream from the worker's stream id, plays its audio back, and encodes its
// video with WebCodecs. fragmenter.ts muxes and sends what the encoder gives.
import {
  type Capture,
  clockOffsetMs,
  EMPTY,
  held,
  type Part,
  type Slot,
  tellState,
} from "./capture-state";
import { errorText, FRAME_RATE, pickEncoder } from "./encoder-pick";
import { closeFragment, takeChunk } from "./fragmenter";
import type { StatusReply, StopReason } from "./offscreen-messages";

const FRAME_WIDTH_PX = 1280;
const FRAME_HEIGHT_PX = 720;
const KEYFRAME_INTERVAL_US = 2_000_000;
const MAX_ENCODE_QUEUE = 15;
const CLOCK_STEP_LIMIT_MS = 1000;

// lib.dom does not declare the processor that turns a track into frames.
interface FrameSource {
  readonly readable: ReadableStream<VideoFrame>;
}
type FrameSourceMaker = new (init: { track: MediaStreamTrack }) => FrameSource;
const TrackProcessor = (globalThis as unknown as { MediaStreamTrackProcessor: FrameSourceMaker })
  .MediaStreamTrackProcessor;

// Each async step checks the capture's phase, since a stop or a failure can land while it waits.
let running: Slot<Capture> = EMPTY;

export function status(): StatusReply {
  return running.kind === "held"
    ? {
        kind: "capturing",
        capture_id: running.value.captureId,
        session_id: running.value.sessionId,
      }
    : { kind: "idle" };
}

function openTabStream(streamId: string): Promise<MediaStream> {
  const source = { chromeMediaSource: "tab", chromeMediaSourceId: streamId };
  // Chrome's tab capture reads the legacy `mandatory` constraints, which lib.dom does not type.
  const constraints = {
    audio: { mandatory: source },
    video: {
      mandatory: {
        ...source,
        // Equal bounds make Chrome letterbox into one size, so a window resize keeps the part.
        minWidth: FRAME_WIDTH_PX,
        maxWidth: FRAME_WIDTH_PX,
        minHeight: FRAME_HEIGHT_PX,
        maxHeight: FRAME_HEIGHT_PX,
        maxFrameRate: FRAME_RATE,
      },
    },
  } as unknown as MediaStreamConstraints;
  return navigator.mediaDevices.getUserMedia(constraints);
}

async function playBack(stream: MediaStream): Promise<Slot<AudioContext>> {
  if (stream.getAudioTracks().length === 0) return EMPTY;
  const context = new AudioContext({ latencyHint: "interactive" });
  context.createMediaStreamSource(stream).connect(context.destination);
  await context.resume();
  return held(context);
}

export async function start(streamId: string, sessionId: string, captureId: string): Promise<void> {
  if (running.kind === "held") {
    throw new Error(`capture ${running.value.captureId} is still running`);
  }
  const stream = await openTabStream(streamId);
  const [videoTrack] = stream.getVideoTracks();
  if (videoTrack === undefined) {
    for (const track of stream.getTracks()) track.stop();
    throw new Error("the tab stream has no video track");
  }
  const current: Capture = {
    sessionId,
    captureId,
    stream,
    videoTrack,
    playback: await playBack(stream),
    phase: "running",
    reader: EMPTY,
    readingDone: Promise.resolve(),
    encoder: EMPTY,
    description: EMPTY,
    part: EMPTY,
    partCount: 0,
    openFragment: EMPTY,
    fragmentIndex: 0,
    lastSentIndex: 0,
    lastKeyRequestUs: Number.NEGATIVE_INFINITY,
    skippedFrameCount: 0,
    droppedFragmentCount: 0,
  };
  running = held(current);
  videoTrack.addEventListener("ended", () => void endByTrack(current));
  current.readingDone = readFrames(current).catch((error: unknown) => {
    fail(current, error);
  });
}

async function readFrames(current: Capture): Promise<void> {
  const reader = new TrackProcessor({ track: current.videoTrack }).readable.getReader();
  current.reader = held(reader);
  for (;;) {
    const { value: frame, done } = await reader.read();
    if (done) return;
    try {
      if (current.phase === "running") await encodeFrame(current, frame);
    } finally {
      frame.close();
    }
    if (current.phase !== "running") return;
  }
}

// Ends the open part when the frame size or the clock offset changed, so the next frame starts
// a part with its own init segment and placement.
async function endPartOnChange(current: Capture, arrival: FrameArrival): Promise<void> {
  const { widthPx, heightPx, clockOffsetMs: offsetMs } = arrival;
  if (current.encoder.kind === "empty") {
    await openEncoder(current, widthPx, heightPx);
    return;
  }
  const { encoder, config, codec } = current.encoder.value;
  if (widthPx !== config.width || heightPx !== config.height) {
    await endPart(current);
    const resized = { ...config, width: widthPx, height: heightPx };
    encoder.configure(resized);
    current.encoder = held({ encoder, config: resized, codec });
    current.description = EMPTY;
    return;
  }
  // A sleep or a clock change. A sleep breaks the monotonic placement, so a new part starts
  // either way; the writer decides which offset the new part keeps.
  if (
    current.part.kind === "held" &&
    Math.abs(offsetMs - current.part.value.clockOffsetMs) > CLOCK_STEP_LIMIT_MS
  ) {
    await endPart(current);
  }
}

// The clock readings are the frame's arrival, taken before any wait on the encoder.
interface FrameArrival {
  readonly monoMs: number;
  readonly clockOffsetMs: number;
  readonly timestampUs: number;
  readonly widthPx: number;
  readonly heightPx: number;
}

function openPart(current: Capture, arrival: FrameArrival): Part {
  current.partCount += 1;
  const part: Part = {
    number: current.partCount,
    clockOffsetMs: arrival.clockOffsetMs,
    firstArrivalMonoMs: arrival.monoMs,
    firstTimestampUs: arrival.timestampUs,
    widthPx: arrival.widthPx,
    heightPx: arrival.heightPx,
    initBase64: EMPTY,
    firstKey: "owed",
  };
  current.part = held(part);
  return part;
}

async function encodeFrame(current: Capture, frame: VideoFrame): Promise<void> {
  const arrival: FrameArrival = {
    monoMs: performance.now(),
    clockOffsetMs: clockOffsetMs(),
    timestampUs: frame.timestamp,
    widthPx: frame.displayWidth & ~1,
    heightPx: frame.displayHeight & ~1,
  };
  await endPartOnChange(current, arrival);
  if (current.phase !== "running" || current.encoder.kind === "empty") return;
  const part = current.part.kind === "held" ? current.part.value : openPart(current, arrival);
  const { encoder } = current.encoder.value;
  if (encoder.encodeQueueSize >= MAX_ENCODE_QUEUE) {
    current.skippedFrameCount += 1;
    return;
  }
  const isKeyRequested =
    part.firstKey === "owed" || frame.timestamp - current.lastKeyRequestUs >= KEYFRAME_INTERVAL_US;
  if (isKeyRequested) {
    part.firstKey = "requested";
    current.lastKeyRequestUs = frame.timestamp;
  }
  encoder.encode(frame, { keyFrame: isKeyRequested });
}

async function openEncoder(current: Capture, widthPx: number, heightPx: number): Promise<void> {
  const chosen = await pickEncoder(widthPx, heightPx);
  if (chosen === undefined) {
    throw new Error(`no supported video encoder for ${widthPx}x${heightPx}`);
  }
  if (current.phase !== "running") return;
  const encoder = new VideoEncoder({
    output: (chunk, metadata) => {
      try {
        takeChunk(current, chunk, metadata);
      } catch (error) {
        fail(current, error);
      }
    },
    error: (error) => {
      fail(current, error);
    },
  });
  encoder.configure(chosen.config);
  current.encoder = held({ encoder, config: chosen.config, codec: chosen.codec });
  console.info("lifefs-meet video: capturing", {
    codec: chosen.config.codec,
    width_px: widthPx,
    height_px: heightPx,
  });
  tellState(current, "capturing", null);
}

// Waits for every frame of the part to come out of the encoder, then sends its open fragment.
async function endPart(current: Capture): Promise<void> {
  if (current.encoder.kind === "held") await current.encoder.value.encoder.flush();
  closeFragment(current, { kind: "part_end" });
  current.part = EMPTY;
}

// Sends what the encoder still holds, then releases the stream. Resolves to the last fragment
// index sent, 0 when none was.
async function finish(current: Capture): Promise<number> {
  if (current.phase === "running") current.phase = "stopping";
  if (current.reader.kind === "held") await current.reader.value.cancel().catch(() => undefined);
  await current.readingDone;
  if (current.encoder.kind === "held" && current.encoder.value.encoder.state === "configured") {
    await current.encoder.value.encoder.flush().catch((error: unknown) => {
      console.warn("lifefs-meet video: encoder flush failed:", errorText(error));
    });
  }
  closeFragment(current, { kind: "part_end" });
  tearDown(current);
  return current.lastSentIndex;
}

function tearDown(current: Capture): void {
  if (current.phase === "torn_down") return;
  current.phase = "torn_down";
  if (current.reader.kind === "held") current.reader.value.cancel().catch(() => undefined);
  for (const track of current.stream.getTracks()) track.stop();
  if (current.encoder.kind === "held" && current.encoder.value.encoder.state !== "closed") {
    current.encoder.value.encoder.close();
  }
  if (current.playback.kind === "held") current.playback.value.close().catch(() => undefined);
  if (running.kind === "held" && running.value === current) running = EMPTY;
  console.info("lifefs-meet video: capture closed", {
    capture_id: current.captureId,
    fragments: current.fragmentIndex,
    skipped_frames: current.skippedFrameCount,
    dropped_fragments: current.droppedFragmentCount,
  });
}

function fail(current: Capture, error: unknown): void {
  if (current.phase === "torn_down") return;
  const text = errorText(error);
  console.info("lifefs-meet video: failed:", text);
  tearDown(current);
  tellState(current, "failed", text);
}

async function endByTrack(current: Capture): Promise<void> {
  if (current.phase !== "running") return;
  await finish(current);
  tellState(current, "stopped", "track_ended");
}

/** Ends the running capture, if any, and resolves when its last fragment went to the worker. */
export async function stop(reason: StopReason): Promise<void> {
  if (running.kind === "empty") return;
  const current = running.value;
  switch (reason) {
    // After the tab left Meet, its last frames may show another page, so they are dropped.
    case "tab_gone":
      tearDown(current);
      return;
    case "not_wanted":
      await finish(current);
      return;
  }
}
