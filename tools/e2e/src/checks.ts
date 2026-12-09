import { z } from "zod";
import { missingSentences } from "./script";

export const NOTE_DEADLINE_MS = 5 * 60 * 1000;
/** Seen: transcribe and extract of a 2 min call's audio end about 1 min after the note. */
export const MEETING_JOBS_MS = 5 * 60 * 1000;

export const runEvidence = z.object({
  kind: z.enum(["meet", "huddle"]),
  runId: z.string(),
  callCode: z.string(),
  callEndedAtUtc: z.iso.datetime(),
  noteCount: z.number().int(),
  noteWrittenAtUtc: z.iso.datetime().nullable(),
  noteText: z.string(),
  observationCount: z.number().int(),
  lastSeq: z.number().int(),
  failedQuotes: z.number().int(),
  reprocessBytesWritten: z.number().int(),
  rejoinCount: z.number().int(),
  // A solo run has one account: the host speaks both parts and stays in the call.
  isSolo: z.boolean().default(false),
});
export type RunEvidence = z.infer<typeof runEvidence>;

export interface CheckOutcome {
  readonly name: string;
  readonly isPassing: boolean;
  readonly detail: string;
}

const outcome = (name: string, isPassing: boolean, detail: string): CheckOutcome => ({
  name,
  isPassing,
  detail,
});

function noteLatencyMs(evidence: RunEvidence): number | undefined {
  if (evidence.noteWrittenAtUtc === null) return undefined;
  return Date.parse(evidence.noteWrittenAtUtc) - Date.parse(evidence.callEndedAtUtc);
}

export function evaluateRun(evidence: RunEvidence): CheckOutcome[] {
  const latencyMs = noteLatencyMs(evidence);
  const missing = missingSentences(evidence.noteText);
  return [
    outcome(
      "observation count equals the extension's last seq",
      evidence.observationCount === evidence.lastSeq,
      `${String(evidence.observationCount)} observations, last seq ${String(evidence.lastSeq)}`,
    ),
    outcome("exactly one note", evidence.noteCount === 1, `${String(evidence.noteCount)} notes`),
    outcome(
      "note within 5 min of the call end",
      latencyMs !== undefined && latencyMs <= NOTE_DEADLINE_MS,
      latencyMs === undefined ? "no note" : `${String(Math.round(latencyMs / 1000))} s`,
    ),
    outcome(
      "every scripted sentence is in the transcript",
      missing.length === 0,
      missing.length === 0 ? "all present" : `missing: ${missing.join(" | ")}`,
    ),
    outcome(
      "0 failed quotes",
      evidence.failedQuotes === 0,
      `${String(evidence.failedQuotes)} failed`,
    ),
    outcome(
      "reprocess writes 0 bytes",
      evidence.reprocessBytesWritten === 0,
      `${String(evidence.reprocessBytesWritten)} bytes`,
    ),
    evidence.isSolo
      ? outcome(
          "the solo host stayed in the call for both parts",
          evidence.rejoinCount === 0,
          `${String(evidence.rejoinCount)} rejoins`,
        )
      : outcome(
          "the bot left and rejoined once",
          evidence.rejoinCount === 1,
          `${String(evidence.rejoinCount)} rejoins`,
        ),
  ];
}
