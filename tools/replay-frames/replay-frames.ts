// Replays failed Meet frames through the extension's MeetReader, so a decoder change can be
// checked against frames a real call could not read.
// Usage: bun tools/replay-frames/replay-frames.ts <debug folder or frames.jsonl>
// Each line of frames.jsonl is a `frame_failed` message. A line saved without bytes is skipped.
import { existsSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { MeetReader } from "../../apps/extension/src/page/meet-reader";
import {
  type Notice,
  type Reading,
  readLabel,
} from "../../apps/extension/src/shared/page-messages";

const FRAMES_FILE = "frames.jsonl";

const failedFrameSchema = z.object({
  channel: readLabel,
  at: z.string(),
  reason: z.string(),
  skeleton: z.string(),
  byte_length: z.number(),
  bytes_base64: z.string().nullable(),
});

function framesPath(target: string): string {
  if (!statSync(target).isDirectory()) return target;
  for (const candidate of [join(target, FRAMES_FILE), join(target, "debug", FRAMES_FILE)]) {
    if (existsSync(candidate)) return candidate;
  }
  throw new Error(`no ${FRAMES_FILE} in ${target}`);
}

function describeReading(reading: Reading): string {
  switch (reading.kind) {
    case "caption":
      return `caption ${reading.utteranceId} v${String(reading.version)} from ${reading.speaker || reading.deviceId}: ${JSON.stringify(reading.text)}`;
    case "chat":
      return `chat ${reading.messageId} from ${reading.sender}: ${JSON.stringify(reading.text)}`;
    case "roster":
      return `roster of ${String(reading.participants.length)}`;
  }
}

async function main(): Promise<void> {
  const target = process.argv[2];
  if (target === undefined) {
    console.error("usage: bun tools/replay-frames/replay-frames.ts <debug folder or frames.jsonl>");
    process.exit(2);
  }

  let readings: Reading[] = [];
  let failures: Extract<Notice, { kind: "frame_failed" }>[] = [];
  // One reader for the whole file, as in the page: names from collections frames carry over.
  const reader = new MeetReader({
    now: Date.now,
    emit: (reading) => readings.push(reading),
    notice: (notice) => {
      if (notice.kind === "frame_failed") failures.push(notice);
    },
  });

  const path = framesPath(target);
  const lines = readFileSync(path, "utf8").split("\n").filter(Boolean);
  const tally = { decoded: 0, failing: 0, skipped: 0 };
  console.log(`${path}: ${String(lines.length)} frames`);
  for (const [index, line] of lines.entries()) {
    const frame = failedFrameSchema.parse(JSON.parse(line));
    const heading = `#${String(index + 1)} ${frame.channel} at ${frame.at}, was ${frame.reason}`;
    if (frame.bytes_base64 === null) {
      tally.skipped += 1;
      console.log(
        `${heading}: skipped, no bytes (${String(frame.byte_length)} bytes, ${frame.skeleton})`,
      );
      continue;
    }
    readings = [];
    failures = [];
    // The reader reports only the first failures per call; each replayed frame must report.
    reader.newCall();
    await reader.frame(frame.channel, Buffer.from(frame.bytes_base64, "base64"));
    const [failure] = failures;
    if (failure !== undefined) {
      tally.failing += 1;
      console.log(`${heading}: still fails, ${failure.reason}; skeleton ${failure.skeleton}`);
      continue;
    }
    tally.decoded += 1;
    const outcome = readings.length > 0 ? readings.map(describeReading).join("; ") : "no reading";
    console.log(`${heading}: decodes, ${outcome}`);
  }
  console.log(
    `decoded ${String(tally.decoded)}, still failing ${String(tally.failing)}, skipped ${String(tally.skipped)}`,
  );
}

await main();
