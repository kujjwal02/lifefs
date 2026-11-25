import { type AsyncState, AsyncView } from "@lifefs/ui";
import { type ReactNode, type RefObject, useMemo } from "react";
import type { WholeTranscript } from "../client/queries";
import type { TranscriptLine } from "../client/schema";
import { type Playback, usePlayheadLines } from "./playback";
import type { SegmentFocus } from "./segment-focus";
import { speakerColours } from "./speaker-colours";
import { useRovingStop } from "./transcript-roving";
import { useFollow, useSegmentFocus } from "./transcript-scroll";
import { seqInTurn, TurnBlock } from "./transcript-turn";
import { turnsOf } from "./transcript-turns";

function Lines({
  lines,
  playback,
  seekLine,
  scroller,
  focus,
}: {
  readonly lines: readonly TranscriptLine[];
  readonly playback: Playback;
  readonly seekLine: (positionMs: number) => void;
  readonly scroller: RefObject<HTMLDivElement | null>;
  readonly focus: SegmentFocus;
}) {
  const { holdingIndex, startedIndex } = usePlayheadLines(playback, lines);
  const turns = useMemo(() => turnsOf(lines), [lines]);
  const colours = useMemo(() => speakerColours(lines), [lines]);
  // In a silence no line is marked and the follow stays put; the tab stop keeps the last line.
  const currentSeq = lines[holdingIndex]?.seq;
  const { stopSeq, roving } = useRovingStop(lines, startedIndex, scroller);
  useFollow(scroller, currentSeq);
  useSegmentFocus(scroller, focus);
  return (
    <ol className="flex flex-col pb-6">
      {turns.map((turn) => (
        <TurnBlock
          key={turn.firstIndex}
          turn={turn}
          speakerClass={
            turn.speaker === null ? "text-muted" : (colours.get(turn.speaker)?.text ?? "text-muted")
          }
          currentSeqInTurn={seqInTurn(turn, currentSeq)}
          tabStopSeqInTurn={seqInTurn(turn, stopSeq)}
          seekLine={seekLine}
          roving={roving}
        />
      ))}
    </ol>
  );
}

/**
 * The transcript, inside the scroll box `scroller` names. The current segment follows
 * `playback`, the call's clock; a click on a segment hands its start to `seekLine`, and `focus`
 * shows a cited segment. Pass a stable `seekLine`, or every segment rerenders.
 */
export function Transcript({
  transcript,
  playback,
  seekLine,
  scroller,
  focus,
}: {
  readonly transcript: WholeTranscript;
  readonly playback: Playback;
  readonly seekLine: (positionMs: number) => void;
  readonly scroller: RefObject<HTMLDivElement | null>;
  readonly focus: SegmentFocus;
}): ReactNode {
  return (
    <AsyncView
      state={transcriptState(transcript)}
      loadingLabel="Reading the transcript"
      empty={{
        title: "No transcript yet",
        children: "It appears here when the call is transcribed.",
      }}
    >
      {(shown) => (
        <Lines
          lines={shown}
          playback={playback}
          seekLine={seekLine}
          scroller={scroller}
          focus={focus}
        />
      )}
    </AsyncView>
  );
}

function transcriptState(transcript: WholeTranscript): AsyncState<readonly TranscriptLine[]> {
  switch (transcript.status) {
    case "loading":
      return { status: "loading" };
    case "failed":
      return { status: "error", message: transcript.message, retry: transcript.retry };
    case "reading":
    case "complete":
      return transcript.lines.length === 0
        ? { status: "empty" }
        : { status: "ready", value: transcript.lines };
  }
}
