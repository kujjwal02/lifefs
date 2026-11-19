// Splits an answer into plain text and citations. The server writes a citation as
// `[meeting:<uuid>:seq:N]` and checks it against the store before it sends it.

export type AnswerPart =
  | { readonly kind: "text"; readonly text: string }
  | {
      readonly kind: "citation";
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

export function splitCitations(answerText: string): AnswerPart[] {
  const shownText = answerText.replace(unfinishedCitationPattern, "");
  const parts: AnswerPart[] = [];
  const chipNumbers = new Map<string, number>();
  let textStart = 0;
  for (const match of shownText.matchAll(citationPattern)) {
    const [marker, meetingId, seqDigits] = match;
    if (meetingId === undefined || seqDigits === undefined) continue;
    if (match.index > textStart) {
      parts.push({ kind: "text", text: shownText.slice(textStart, match.index) });
    }
    const citedLine = `${meetingId.toLowerCase()}:${seqDigits}`;
    const chipNumber = chipNumbers.get(citedLine) ?? chipNumbers.size + 1;
    chipNumbers.set(citedLine, chipNumber);
    parts.push({ kind: "citation", meetingId, seq: Number(seqDigits), chipNumber });
    textStart = match.index + marker.length;
  }
  if (textStart < shownText.length) parts.push({ kind: "text", text: shownText.slice(textStart) });
  return parts;
}

/** The `afterSeq` of the transcript page that starts at the cited line. */
export function pageBefore(seq: number): number | null {
  return seq === 0 ? null : seq - 1;
}
