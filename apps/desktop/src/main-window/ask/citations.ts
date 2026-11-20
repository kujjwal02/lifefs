// Splits an answer into plain text and citations. The server writes a citation as
// `[meeting:<uuid>:seq:N]` and checks it against the store before it sends it. Its list at the
// end of the answer is the final word: a mark not on it is not shown.
import type { Citation } from "../client/schema";

type AnswerPart =
  | { readonly kind: "text"; readonly start: number; readonly text: string }
  | {
      readonly kind: "citation";
      /** Where the mark starts in the answer, unique within one answer. */
      readonly start: number;
      readonly meetingId: string;
      /** The transcript line the answer cites. */
      readonly seq: number;
      /** The number on the chip, from 1. A line cited twice keeps its number. */
      readonly chipNumber: number;
    };

const citationPattern = /\[meeting:([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}):seq:(\d+)\]/gi;

// A citation that is still streaming would show as raw text for a moment, so the tail is held
// back until its closing bracket arrives.
const unfinishedCitationPattern = /\[m(?:e(?:e(?:t(?:i(?:n(?:g(?::[0-9a-f:seq-]*)?)?)?)?)?)?)?$/i;

function isListed(listed: readonly Citation[], meetingId: string, seq: number): boolean {
  const id = meetingId.toLowerCase();
  return listed.some(
    (citation) => citation.meeting_id.toLowerCase() === id && citation.seq === seq,
  );
}

/**
 * The parts of an answer. `listed` is the server's citation list once the answer is complete,
 * or `null` while it streams.
 */
export function splitCitations(
  answerText: string,
  listed: readonly Citation[] | null,
): AnswerPart[] {
  const shownText = answerText.replace(unfinishedCitationPattern, "");
  const parts: AnswerPart[] = [];
  const chipNumbers = new Map<string, number>();
  let textStart = 0;
  for (const match of shownText.matchAll(citationPattern)) {
    const [marker, meetingId, seqDigits] = match;
    if (meetingId === undefined || seqDigits === undefined) continue;
    if (match.index > textStart) {
      parts.push({ kind: "text", start: textStart, text: shownText.slice(textStart, match.index) });
    }
    textStart = match.index + marker.length;
    const seq = Number(seqDigits);
    if (listed !== null && !isListed(listed, meetingId, seq)) continue;
    const citedLine = `${meetingId.toLowerCase()}:${seqDigits}`;
    const chipNumber = chipNumbers.get(citedLine) ?? chipNumbers.size + 1;
    chipNumbers.set(citedLine, chipNumber);
    parts.push({ kind: "citation", start: match.index, meetingId, seq, chipNumber });
  }
  if (textStart < shownText.length) {
    parts.push({ kind: "text", start: textStart, text: shownText.slice(textStart) });
  }
  return parts;
}
