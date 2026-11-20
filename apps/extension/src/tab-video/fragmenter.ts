// Groups the encoder's chunks into fMP4 fragments, one per keyframe interval, and sends each to
// the worker.
import {
  type Capture,
  clockOffsetMs,
  EMPTY,
  type EncodedSample,
  held,
  type Part,
  tellWorker,
} from "./capture-state";
import { base64Of, copyOf, FRAME_RATE } from "./encoder-pick";
import { fragment, initSegment, type MuxedSample } from "./fmp4";

const TICKS_PER_US = 0.09;
const TICKS_PER_MS = 90;
const STOP_SAMPLE_TICKS = 90000 / FRAME_RATE;
// The native host takes frames up to 8 MB.
const MAX_FRAGMENT_BASE64_CHARS = 7 * 1024 * 1024;

/** What ends a fragment: the next keyframe, or the end of the part or the capture. */
export type FragmentEnd =
  | { readonly kind: "next_key"; readonly timestampUs: number }
  | { readonly kind: "part_end" };

/** Takes one encoded chunk. Throws when the encoder gave no decoder description. */
export function takeChunk(
  current: Capture,
  chunk: EncodedVideoChunk,
  metadata: EncodedVideoChunkMetadata | undefined,
): void {
  if (current.phase === "torn_down") return;
  const description = metadata?.decoderConfig?.description;
  if (description !== undefined) current.description = held(copyOf(description));
  if (current.part.kind === "empty" || current.encoder.kind === "empty") return;
  const part = current.part.value;
  const isKey = chunk.type === "key";
  if (part.initBase64.kind === "empty") {
    // A part must start on a keyframe so it decodes on its own.
    if (!isKey) return;
    if (current.description.kind === "empty") {
      throw new Error("the encoder gave no decoder description");
    }
    part.initBase64 = held(
      base64Of(
        initSegment({
          codec: current.encoder.value.codec,
          widthPx: part.widthPx,
          heightPx: part.heightPx,
          description: current.description.value,
        }),
      ),
    );
  }
  if (isKey) closeFragment(current, { kind: "next_key", timestampUs: chunk.timestamp });
  const bytes = new Uint8Array(chunk.byteLength);
  chunk.copyTo(bytes);
  const sample: EncodedSample = { bytes, timestampUs: chunk.timestamp, isKey };
  if (current.openFragment.kind === "empty") current.openFragment = held([sample]);
  else current.openFragment.value.push(sample);
}

function muxedSamples(part: Part, samples: readonly EncodedSample[], end: FragmentEnd) {
  // Ticks from the part's start for each sample, so rounding does not add up over a part.
  const ticksOf = (timestampUs: number): number =>
    Math.round((timestampUs - part.firstTimestampUs) * TICKS_PER_US);
  const startTicks = samples.map((sample) => ticksOf(sample.timestampUs));
  const lastStartTicks = startTicks.at(-1) ?? 0;
  const lastSampleEndTicks =
    end.kind === "part_end" ? lastStartTicks + STOP_SAMPLE_TICKS : ticksOf(end.timestampUs);
  const muxed: MuxedSample[] = samples.map((sample, position) => {
    const startTick = startTicks[position] ?? 0;
    const endTick = startTicks[position + 1] ?? lastSampleEndTicks;
    return {
      bytes: sample.bytes,
      isKey: sample.isKey,
      durationTicks: Math.max(0, endTick - startTick),
    };
  });
  return { muxed, baseDecodeTicks: startTicks[0] ?? 0 };
}

function roundedMs(seconds: number): number {
  return Math.round(seconds * 1e4) / 10;
}

/** Sends the open fragment, if any. */
export function closeFragment(current: Capture, end: FragmentEnd): void {
  if (
    current.openFragment.kind === "empty" ||
    current.part.kind === "empty" ||
    current.encoder.kind === "empty"
  ) {
    return;
  }
  const part = current.part.value;
  const samples = current.openFragment.value;
  current.openFragment = EMPTY;
  const first = samples[0];
  if (first === undefined || part.initBase64.kind === "empty") return;
  const { muxed, baseDecodeTicks } = muxedSamples(part, samples, end);
  current.fragmentIndex += 1;
  const bytesBase64 = base64Of(
    fragment({ sequenceNumber: current.fragmentIndex, baseDecodeTicks, samples: muxed }),
  );
  if (bytesBase64.length > MAX_FRAGMENT_BASE64_CHARS) {
    current.droppedFragmentCount += 1;
    console.warn("lifefs-meet video: dropped an oversized fragment", {
      index: current.fragmentIndex,
      base64_chars: bytesBase64.length,
      dropped_count: current.droppedFragmentCount,
    });
    return;
  }
  const durationTicks = muxed.reduce((sum, sample) => sum + sample.durationTicks, 0);
  const playback = current.playback;
  tellWorker({
    target: "worker",
    type: "video_fragment",
    fragment: {
      session_id: current.sessionId,
      meeting_code: current.meetingCode,
      capture_id: current.captureId,
      part: part.number,
      codec: current.encoder.value.codec,
      width_px: part.widthPx,
      height_px: part.heightPx,
      init_base64: part.initBase64.value,
      index: current.fragmentIndex,
      first_frame_utc_ms:
        part.clockOffsetMs +
        part.firstArrivalMonoMs +
        (first.timestampUs - part.firstTimestampUs) / 1000,
      duration_ms: durationTicks / TICKS_PER_MS,
      frame_count: samples.length,
      // The writer keeps a part on its earlier offset when the step came with no sleep, since
      // the audio keeps its clock reading then.
      part_clock_offset_ms: part.clockOffsetMs,
      clock_offset_ms: clockOffsetMs(),
      playback_latency_ms:
        playback.kind === "held" ? roundedMs(playback.value.outputLatency) : null,
      playback_base_latency_ms:
        playback.kind === "held" ? roundedMs(playback.value.baseLatency) : null,
      bytes_base64: bytesBase64,
    },
  });
  current.lastSentIndex = current.fragmentIndex;
}
