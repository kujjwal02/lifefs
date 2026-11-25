import { cn } from "@lifefs/ui";
import { Fragment, memo, type MouseEvent, useEffect, useRef } from "react";
import { clockOf } from "./call-clock";
import type { Turn } from "./transcript-turns";
import { isSpoken, type SegmentRoving, segmentMoveOf } from "./transcript-roving";

/**
 * How long a click waits for a second one before it plays. A double click selects a word, and
 * its first click must not play. Neither Tauri nor WebKit gives a page the system's double-click
 * interval, so this is the macOS default of 500 ms; an owner who set a slower speed in System
 * Settings plays once on a slow double click, then selects.
 */
const WORD_SELECT_WAIT_MS = 500;

/** Plays from `startMs` on a lone click, but not on a click that selects text. */
function useClickSeek(seekLine: (positionMs: number) => void, startMs: number) {
  const pendingSeek = useRef(0);
  useEffect(
    () => () => {
      window.clearTimeout(pendingSeek.current);
    },
    [],
  );
  return (event: MouseEvent) => {
    window.clearTimeout(pendingSeek.current);
    // A second or third click selects a word or a line; the owner meant to copy, not to play.
    if (event.detail > 1) return;
    // A drag that selects text ends in a click, for the same reason.
    const selection = window.getSelection();
    if (selection !== null && !selection.isCollapsed && selection.toString() !== "") return;
    // An assistive technology's press has no click count and no second click to wait for.
    if (event.detail === 0) {
      seekLine(startMs);
      return;
    }
    pendingSeek.current = window.setTimeout(() => {
      seekLine(startMs);
    }, WORD_SELECT_WAIT_MS);
  };
}

/**
 * One segment: text the owner can select, which plays from its start on a click, Enter or Space.
 * Arrow keys, Home and End move focus between segments. Segments are memoised on plain values,
 * so a new current line rerenders two of them.
 */
const Segment = memo(function Segment({
  seq,
  text,
  startMs,
  isCurrent,
  isTabStop,
  seekLine,
  roving,
}: {
  readonly seq: number;
  readonly text: string;
  readonly startMs: number;
  readonly isCurrent: boolean;
  readonly isTabStop: boolean;
  readonly seekLine: (positionMs: number) => void;
  readonly roving: SegmentRoving;
}) {
  const onClick = useClickSeek(seekLine, startMs);
  return (
    // biome-ignore lint/a11y/useSemanticElements: a <button> breaks text selection and line wrapping inside the paragraph.
    <span
      data-seq={seq}
      role="button"
      tabIndex={isTabStop ? 0 : -1}
      title={`Play from ${clockOf(startMs)}`}
      aria-current={isCurrent ? "true" : undefined}
      onClick={onClick}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          seekLine(startMs);
          return;
        }
        const move = segmentMoveOf(event.nativeEvent);
        if (move === undefined) return;
        event.preventDefault();
        roving.move(seq, move);
      }}
      onFocus={() => {
        roving.focused(seq);
      }}
      onBlur={(event) => {
        roving.left(event.relatedTarget);
      }}
      className={cn(
        "-mx-0.5 cursor-pointer select-text rounded-sm px-0.5 transition-colors duration-(--duration-press) box-decoration-clone",
        isCurrent ? "bg-accent-soft" : "hover:bg-tint",
      )}
    >
      {text}
    </span>
  );
});

/** Whether `seq` falls in the turn's run of lines, so the turn passes it down as a plain value. */
export function seqInTurn(turn: Turn, seq: number | undefined): number | "none" {
  const first = turn.lines[0]?.seq;
  const last = turn.lines.at(-1)?.seq;
  if (seq === undefined || first === undefined || last === undefined) return "none";
  return seq >= first && seq <= last ? seq : "none";
}

/**
 * One speaker's run of segments. The current and tab stop segments come in as plain values, so
 * when either moves only the turn it leaves and the turn it enters rerender.
 */
export const TurnBlock = memo(function TurnBlock({
  turn,
  speakerClass,
  currentSeqInTurn,
  tabStopSeqInTurn,
  seekLine,
  roving,
}: {
  readonly turn: Turn;
  readonly speakerClass: string;
  readonly currentSeqInTurn: number | "none";
  readonly tabStopSeqInTurn: number | "none";
  readonly seekLine: (positionMs: number) => void;
  readonly roving: SegmentRoving;
}) {
  return (
    <li className="mt-3 px-2">
      <p className="flex items-baseline gap-2 text-caption">
        <span className={cn("font-semibold", speakerClass)}>
          {turn.speaker ?? "Unknown speaker"}
        </span>
        <span className="font-mono text-muted tabular-nums">
          {clockOf(turn.lines[0]?.start_ms ?? 0)}
        </span>
      </p>
      <p className="mt-0.5">
        {turn.lines.map((line, index) => (
          <Fragment key={line.seq}>
            {index === 0 ? null : " "}
            {isSpoken(line) ? (
              <Segment
                seq={line.seq}
                text={line.text}
                startMs={line.start_ms}
                isCurrent={line.seq === currentSeqInTurn}
                isTabStop={line.seq === tabStopSeqInTurn}
                seekLine={seekLine}
                roving={roving}
              />
            ) : (
              // No words to play or read, but a citation or the follow can still find its place.
              <span data-seq={line.seq} />
            )}
          </Fragment>
        ))}
      </p>
    </li>
  );
});
