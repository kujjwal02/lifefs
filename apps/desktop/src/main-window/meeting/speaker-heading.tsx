// A speaker's name, how sure lifefs is of it, and how long they spoke.
import { Badge, type BadgeTone } from "@lifefs/ui";
import { type Ref, useRef } from "react";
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

/**
 * The heading takes focus through `headingRef` after an action removes the control that had it,
 * as Mark unknown and a merge do.
 */
export function SpeakerHeading({
  speaker,
  totalMs,
  headingRef,
}: {
  readonly speaker: MeetingSpeaker;
  readonly totalMs: number;
  readonly headingRef: Ref<HTMLHeadingElement>;
}) {
  const badge = identityBadge(speaker.identity);
  return (
    <div className="flex items-center gap-2">
      <h2 ref={headingRef} tabIndex={-1} className="font-semibold">
        {speakerTitle(speaker)}
      </h2>
      <Badge tone={badge.tone}>{badge.word}</Badge>
      <TalkTime spokenMs={speaker.spoken_ms} totalMs={totalMs} />
    </div>
  );
}

/** Each speaker's heading, so focus can move to a heading whose row did not ask for it. */
export interface SpeakerHeadings {
  readonly refFor: (speaker: number) => (heading: HTMLHeadingElement | null) => void;
  readonly heading: (speaker: number) => HTMLHeadingElement | null;
}

export function useSpeakerHeadings(): SpeakerHeadings {
  const headings = useRef(new Map<number, HTMLHeadingElement>());
  // One callback per speaker, so React does not detach and reattach each heading on every render.
  const refs = useRef(new Map<number, (heading: HTMLHeadingElement | null) => void>());
  return {
    refFor: (speaker) => {
      const known = refs.current.get(speaker);
      if (known !== undefined) return known;
      const ref = (heading: HTMLHeadingElement | null) => {
        if (heading === null) headings.current.delete(speaker);
        else headings.current.set(speaker, heading);
      };
      refs.current.set(speaker, ref);
      return ref;
    },
    heading: (speaker) => headings.current.get(speaker) ?? null,
  };
}
