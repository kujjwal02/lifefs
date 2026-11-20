// A speaker's name, how sure lifefs is of it, and how long they spoke.
import { Badge, type BadgeTone } from "@lifefs/ui";
import { talkTime } from "../../format";
import type { MeetingSpeaker, SpeakerIdentity } from "../client/schema";

function identityBadge(identity: SpeakerIdentity): { tone: BadgeTone; word: string } {
  switch (identity) {
    case "unassigned":
      return { tone: "neutral", word: "Not named" };
    case "suggested":
      return { tone: "info", word: "Suggested" };
    case "confirmed":
      return { tone: "success", word: "Confirmed" };
    case "marked_unknown":
      return { tone: "neutral", word: "Unknown" };
  }
}

export function speakerTitle(speaker: MeetingSpeaker): string {
  return speaker.name ?? `Speaker ${String(speaker.speaker + 1)}`;
}

/** "18 min · 62%" of the meeting's speech; nothing when the meeting has no speaker separation. */
function TalkTime({ spokenMs, totalMs }: { readonly spokenMs: number; readonly totalMs: number }) {
  if (totalMs === 0) return null;
  const share = Math.round((spokenMs / totalMs) * 100);
  return (
    <span className="ml-auto text-caption text-muted tabular-nums">
      <span className="sr-only">Spoke for </span>
      {talkTime(spokenMs)} · {share}%<span className="sr-only"> of the meeting's speech</span>
    </span>
  );
}

export function SpeakerHeading({
  speaker,
  totalMs,
}: {
  readonly speaker: MeetingSpeaker;
  readonly totalMs: number;
}) {
  const badge = identityBadge(speaker.identity);
  return (
    <div className="flex items-center gap-2">
      <span className="font-semibold">{speakerTitle(speaker)}</span>
      <Badge tone={badge.tone}>{badge.word}</Badge>
      <TalkTime spokenMs={speaker.spoken_ms} totalMs={totalMs} />
    </div>
  );
}
