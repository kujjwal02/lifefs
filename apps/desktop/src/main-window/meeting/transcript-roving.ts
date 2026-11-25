// The transcript's one tab stop. An hour-long call has about a thousand segments, so each one a
// tab stop would put them all between the player and whatever follows the transcript.
import { type RefObject, useCallback, useMemo, useState } from "react";
import type { TranscriptLine } from "../client/schema";
import { isSegment, scrollWithinTranscript, segmentElement } from "./transcript-scroll";

/**
 * Which segment holds the tab stop: the one with focus while focus is in the transcript, and the
 * current one otherwise, so Tab lands where the call is playing.
 */
type RovingStop =
  | { readonly kind: "follows_current" }
  | { readonly kind: "focused"; readonly seq: number };

/** Where a key moves focus among the spoken segments. */
export type SegmentMove = "previous" | "next" | "first" | "last";

const segmentMoves: ReadonlyMap<string, SegmentMove> = new Map([
  ["ArrowUp", "previous"],
  ["ArrowDown", "next"],
  ["Home", "first"],
  ["End", "last"],
]);

/**
 * The move a key asks for. A key held with Shift, Cmd, Ctrl or Alt is the system's: Shift+Arrow
 * extends a text selection, and Cmd or Alt with an arrow moves by line or word.
 */
export function segmentMoveOf(event: KeyboardEvent): SegmentMove | undefined {
  if (event.shiftKey || event.metaKey || event.ctrlKey || event.altKey) return undefined;
  return segmentMoves.get(event.key);
}

/** A segment with no words keeps its place in the transcript but is not a control. */
export function isSpoken(line: TranscriptLine): boolean {
  return line.text.trim() !== "";
}

/** The spoken segment at or before `index`, else the first spoken one, as before the first line. */
function spokenSeqNear(lines: readonly TranscriptLine[], index: number): number | undefined {
  for (let at = Math.min(index, lines.length - 1); at >= 0; at -= 1) {
    const line = lines[at];
    if (line !== undefined && isSpoken(line)) return line.seq;
  }
  return lines.find(isSpoken)?.seq;
}

function movedTo(spoken: readonly TranscriptLine[], fromSeq: number, move: SegmentMove) {
  switch (move) {
    case "first":
      return spoken[0];
    case "last":
      return spoken.at(-1);
    case "previous":
    case "next": {
      const from = spoken.findIndex((line) => line.seq === fromSeq);
      if (from < 0) return undefined;
      return spoken[move === "next" ? from + 1 : from - 1];
    }
  }
}

/** What a segment calls on the keyboard and focus events that move the tab stop. */
export interface SegmentRoving {
  readonly move: (fromSeq: number, move: SegmentMove) => void;
  readonly focused: (seq: number) => void;
  /** Focus left a segment for `next`; leaving the transcript hands the stop back to the player. */
  readonly left: (next: EventTarget | null) => void;
}

/**
 * The segment that holds the tab stop, and the handlers that move it. `startedIndex` is the last
 * line that started at or before the playhead, so in a silence Tab lands on the line just spoken.
 */
export function useRovingStop(
  lines: readonly TranscriptLine[],
  startedIndex: number,
  scroller: RefObject<HTMLDivElement | null>,
): { readonly stopSeq: number | undefined; readonly roving: SegmentRoving } {
  const [stop, setStop] = useState<RovingStop>({ kind: "follows_current" });
  const spoken = useMemo(() => lines.filter(isSpoken), [lines]);
  const move = useCallback(
    (fromSeq: number, segmentMove: SegmentMove) => {
      const target = movedTo(spoken, fromSeq, segmentMove);
      if (target === undefined) return;
      const segment = segmentElement(scroller.current, target.seq);
      if (segment === null) return;
      // The browser's own focus scroll would move the page as well as the transcript.
      segment.focus({ preventScroll: true });
      scrollWithinTranscript(segment, "nearest");
    },
    [spoken, scroller],
  );
  const roving = useMemo(
    (): SegmentRoving => ({
      move,
      focused: (seq) => {
        setStop({ kind: "focused", seq });
      },
      left: (next) => {
        if (!isSegment(next)) setStop({ kind: "follows_current" });
      },
    }),
    [move],
  );
  const stopSeq = stop.kind === "focused" ? stop.seq : spokenSeqNear(lines, startedIndex);
  return { stopSeq, roving };
}
