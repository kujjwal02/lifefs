// Per-channel frame counters of one call, and the failure notices they trigger: the first 20
// failed frames with their bytes, and a parse-gap report after 10 failures in a row.
// A frame over MAX_REPORTED_FRAME_BYTES is reported without its bytes: a native message to the
// app stays under 1 MB.
import { MAX_REPORTED_FRAME_BYTES } from "../shared/message-bounds";
import type { Notice, ReadLabel } from "../shared/page-messages";
import type { Decoded } from "./meet-decoders";
import { bytesToBase64, skeleton } from "./wire-format";

const PARSE_GAP_FIRST = 10;
const PARSE_GAP_REPEAT = 100;
// Failed frames reported with their bytes, per channel and call.
const FAILED_FRAMES_REPORTED = 20;

export type FrameOutcome = "parsed" | "control" | "rejected";

export interface FrameCounters {
  raw: number;
  parsed: number;
  control: number;
  rejected: number;
  consecutive: number;
  reported: number;
}

const newCounters = (): FrameCounters => ({
  raw: 0,
  parsed: 0,
  control: 0,
  rejected: 0,
  consecutive: 0,
  reported: 0,
});

export class FrameAccounting {
  readonly #counters: Record<ReadLabel, FrameCounters> = {
    captions: newCounters(),
    captions_v2: newCounters(),
    collections: newCounters(),
    meet_messages: newCounters(),
  };
  readonly #reasons = new Map<string, number>();
  readonly #options: { readonly now: () => number; readonly notice: (notice: Notice) => void };

  constructor(options: { readonly now: () => number; readonly notice: (notice: Notice) => void }) {
    this.#options = options;
  }

  /** Counts one frame. bytes is the frame as decoded; raw as received, before gzip inflation. */
  note<T>(label: ReadLabel, decoded: Decoded<T>, bytes: Uint8Array, raw: Uint8Array): FrameOutcome {
    const counter = this.#counters[label];
    counter.raw += 1;
    switch (decoded.kind) {
      case "parsed":
        counter.parsed += 1;
        counter.consecutive = 0;
        return "parsed";
      case "control":
        counter.control += 1;
        return "control";
      case "rejected":
        this.#noteRejected(label, decoded.reason, bytes, raw);
        return "rejected";
    }
  }

  /** A new call gets its own budget of reported failures. */
  newCall(): void {
    for (const counter of Object.values(this.#counters)) counter.reported = 0;
  }

  counters(): Record<ReadLabel, FrameCounters> {
    return structuredClone(this.#counters);
  }

  #parseFailures(): number {
    return Object.values(this.#counters).reduce((sum, counter) => sum + counter.rejected, 0);
  }

  #noteRejected(label: ReadLabel, reason: string, bytes: Uint8Array, raw: Uint8Array): void {
    const counter = this.#counters[label];
    counter.rejected += 1;
    counter.consecutive += 1;
    this.#reasons.set(reason, (this.#reasons.get(reason) ?? 0) + 1);
    if (counter.reported < FAILED_FRAMES_REPORTED) {
      counter.reported += 1;
      this.#options.notice({
        kind: "frame_failed",
        channel: label,
        at_ms: this.#options.now(),
        reason,
        skeleton: skeleton(bytes),
        byte_length: raw.length,
        bytes_base64: raw.length <= MAX_REPORTED_FRAME_BYTES ? bytesToBase64(raw) : null,
      });
    }
    const run = counter.consecutive;
    if (run === PARSE_GAP_FIRST || (run > PARSE_GAP_FIRST && run % PARSE_GAP_REPEAT === 0)) {
      const list = [...this.#reasons].map(([name, count]) => `${name}:${String(count)}`).join(",");
      this.#options.notice({
        kind: "parse_gap",
        channel: label,
        consecutive: run,
        parse_failures: this.#parseFailures(),
        detail: `${label}: ${String(run)} frames in a row failed (${list}); skeleton ${skeleton(bytes)}`,
      });
    }
  }
}
