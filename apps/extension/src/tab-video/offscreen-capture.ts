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
import {
  type DrainCause,
  type FrameArrival,
  frameEncode,
  type PhaseEffect,
  type PhaseEvent,
  partChange,
  stepPhase,
} from "./capture-step";
import { errorText, pickEncoder } from "./encoder-pick";
import { closeFragment, takeChunk } from "./fragmenter";
import type { StatusReply, StopReason } from "./offscreen-messages";
import { openCapture, type StartOrder } from "./tab-stream";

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

export async function start(order: StartOrder): Promise<void> {
  if (running.kind === "held") {
    throw new Error(`capture ${running.value.captureId} is still running`);
  }
  const { stream, videoTrack, playback } = await openCapture(order);
  const current: Capture = {
    sessionId: order.sessionId,
    meetingCode: order.meetingCode,
    captureId: order.captureId,
    stream,
    videoTrack,
    playback,
    phase: "running",
    reader: EMPTY,
    readingDone: Promise.resolve(),
    drainDone: Promise.resolve(),
    encoder: EMPTY,
    description: EMPTY,
    part: EMPTY,
    partCount: 0,
    openFragment: EMPTY,
    fragmentIndex: 0,
    lastKeyRequestUs: Number.NEGATIVE_INFINITY,
    skippedFrameCount: 0,
    droppedFragmentCount: 0,
  };
  running = held(current);
  videoTrack.addEventListener("ended", () => {
    follow(current, { kind: "drain_wanted", cause: "track_ended" });
  });
  current.readingDone = readFrames(current).catch((error: unknown) => {
    fail(current, error);
  });
}

async function readFrames(current: Capture): Promise<void> {
  const reader = new MediaStreamTrackProcessor({ track: current.videoTrack }).readable.getReader();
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

/** Steps the capture's phase and runs the effect the step names. Returns the effect run. */
function follow(current: Capture, event: PhaseEvent): PhaseEffect["kind"] {
  const step = stepPhase(current.phase, event);
  current.phase = step.phase;
  switch (step.effect.kind) {
    case "none":
      break;
    case "drain":
      current.drainDone = drain(current, step.effect.cause).catch((error: unknown) => {
        fail(current, error);
      });
      break;
    case "tear_down":
      tearDown(current);
      break;
  }
  return step.effect.kind;
}

// Ends the open part when the frame size or the clock offset changed, so the next frame starts
// a part with its own init segment and placement.
async function endPartOnChange(current: Capture, arrival: FrameArrival): Promise<void> {
  const encoderSize =
    current.encoder.kind === "held"
      ? {
          widthPx: current.encoder.value.config.width,
          heightPx: current.encoder.value.config.height,
        }
      : undefined;
  const partOffsetMs = current.part.kind === "held" ? current.part.value.clockOffsetMs : undefined;
  const change = partChange(encoderSize, partOffsetMs, arrival);
  switch (change.kind) {
    case "none":
      return;
    case "open_encoder":
      await openEncoder(current, arrival.widthPx, arrival.heightPx);
      return;
    case "resize":
      await endPart(current);
      resizeEncoder(current, arrival.widthPx, arrival.heightPx);
      return;
    case "clock_step":
      await endPart(current);
      return;
  }
}

function resizeEncoder(current: Capture, widthPx: number, heightPx: number): void {
  if (current.encoder.kind === "empty") return;
  const { encoder, config, codec } = current.encoder.value;
  const resized = { ...config, width: widthPx, height: heightPx };
  encoder.configure(resized);
  current.encoder = held({ encoder, config: resized, codec });
  current.description = EMPTY;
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
  const decided = frameEncode(
    encoder.encodeQueueSize,
    part.firstKey === "owed",
    current.lastKeyRequestUs,
    frame.timestamp,
  );
  switch (decided.kind) {
    case "skip":
      current.skippedFrameCount += 1;
      return;
    case "encode":
      if (decided.isKey) {
        part.firstKey = "requested";
        current.lastKeyRequestUs = frame.timestamp;
      }
      encoder.encode(frame, { keyFrame: decided.isKey });
      return;
  }
}

async function openEncoder(current: Capture, widthPx: number, heightPx: number): Promise<void> {
  const chosen = await pickEncoder(widthPx, heightPx);
  if (chosen === undefined) {
    throw new Error(`no supported video encoder for ${String(widthPx)}x${String(heightPx)}`);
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

// Sends what the encoder still holds, then releases the stream. A track that ended tells the
// worker `stopped`; a stop the worker asked for needs no answer.
async function drain(current: Capture, cause: DrainCause): Promise<void> {
  if (current.reader.kind === "held") await current.reader.value.cancel().catch(() => undefined);
  await current.readingDone;
  if (current.encoder.kind === "held" && current.encoder.value.encoder.state === "configured") {
    await current.encoder.value.encoder.flush().catch((error: unknown) => {
      console.warn("lifefs-meet video: encoder flush failed:", errorText(error));
    });
  }
  // A tab that left Meet or a failure during the wait tore the capture down: send nothing more.
  if (current.phase === "stopping") closeFragment(current, { kind: "part_end" });
  // A failure or a tab that left during the wait already told the worker how the capture ended.
  if (follow(current, { kind: "drained" }) !== "tear_down") return;
  switch (cause) {
    case "track_ended":
      tellState(current, "stopped", "track_ended");
      return;
    case "not_wanted":
      return;
  }
}

function tearDown(current: Capture): void {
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
  const text = errorText(error);
  if (follow(current, { kind: "failed" }) !== "tear_down") {
    // The capture already ended and the worker heard how; the error is kept for the log only.
    console.info("lifefs-meet video: error after the capture ended:", text);
    return;
  }
  console.info("lifefs-meet video: failed:", text);
  tellState(current, "failed", text);
}

/** Ends the running capture, if any, and resolves when its last fragment went to the worker. */
export async function stop(reason: StopReason): Promise<void> {
  if (running.kind === "empty") return;
  const current = running.value;
  switch (reason) {
    case "tab_gone":
      follow(current, { kind: "tab_gone" });
      return;
    case "not_wanted":
      follow(current, { kind: "drain_wanted", cause: "not_wanted" });
      await current.drainDone;
      return;
  }
}
