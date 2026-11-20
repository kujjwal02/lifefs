// Words and tones for the states the inspector shows. Every state pairs a glyph, a word and a
// tone through `Badge`, so colour is never the only cue.
import { Badge, type BadgeTone } from "@lifefs/ui";
import type { CallState, JobKind, JobState, JobView } from "../server/inspector-schema";

interface StateLook {
  readonly word: string;
  readonly tone: BadgeTone;
}

export function callLook(state: CallState): StateLook {
  switch (state) {
    case "detected":
      return { word: "Detected", tone: "info" };
    case "recording":
      return { word: "Recording", tone: "recording" };
    case "paused":
      return { word: "Paused", tone: "warning" };
    case "ended":
      return { word: "Ended", tone: "neutral" };
  }
}

function jobLook(state: JobState): StateLook {
  switch (state) {
    case "queued":
      return { word: "Queued", tone: "neutral" };
    case "leased":
      return { word: "Leased", tone: "working" };
    case "waiting_retry":
      return { word: "Waiting retry", tone: "warning" };
    case "succeeded":
      return { word: "Succeeded", tone: "success" };
    case "failed":
      return { word: "Failed", tone: "danger" };
    case "cancelled":
      return { word: "Cancelled", tone: "neutral" };
  }
}

export function jobStateWord(state: JobState): string {
  return jobLook(state).word;
}

export function callStateWord(state: CallState): string {
  return callLook(state).word;
}

export function jobKindWord(kind: JobKind): string {
  switch (kind) {
    case "transcribe":
      return "Transcript";
    case "match_calendar":
      return "Calendar match";
    case "extract":
      return "Extraction";
    case "render_note":
      return "Render note";
    case "echo_pass":
      return "Echo pass";
  }
}

/** "Failed · transient": the failure kind rides with the word. */
export function JobStateBadge({ job }: { readonly job: JobView }) {
  const look = jobLook(job.state);
  // The server sends `null` where the schema says the field is absent, so `??` reads both.
  const kind = job.failure_kind ?? "none";
  return (
    <Badge tone={look.tone}>
      {look.word}
      {job.state === "failed" && kind !== "none" ? ` · ${kind}` : ""}
    </Badge>
  );
}

/** "heard" becomes "Heard", "pause_requested" becomes "Pause requested". */
export function causeWord(cause: string): string {
  const spaced = cause.replaceAll("_", " ");
  return `${spaced.charAt(0).toUpperCase()}${spaced.slice(1)}`;
}
