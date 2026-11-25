import { type AsyncState, AsyncView, cn } from "@lifefs/ui";
import { compute } from "compute-scroll-into-view";
import { memo, type ReactNode, type RefObject, useEffect, useMemo, useRef } from "react";
import type { WholeTranscript } from "../client/queries";
import type { TranscriptLine } from "../client/schema";
import { type Playback, useCurrentLineIndex } from "./playback";

/** After the owner scrolls, the transcript stops following the player for this long. */
const FOLLOW_PAUSE_MS = 3_000;

/** Keys that scroll a focused list: arrows, page keys, Home, End and Space. */
const scrollKeys = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "]);

const speakerClasses = [
  "text-speaker-1",
  "text-speaker-2",
  "text-speaker-3",
  "text-speaker-4",
  "text-speaker-5",
  "text-speaker-6",
] as const;

/** Each speaker's colour, in the order they first speak, so two labels never share one. */
function speakerColours(lines: readonly TranscriptLine[]): ReadonlyMap<string, string> {
  const colours = new Map<string, string>();
  for (const line of lines) {
    if (line.speaker === null || colours.has(line.speaker)) continue;
    colours.set(line.speaker, speakerClasses[colours.size % speakerClasses.length] ?? "text-muted");
  }
  return colours;
}

/** A position as m:ss, or h:mm:ss past an hour. */
function clockOf(positionMs: number): string {
  const totalSeconds = Math.floor(positionMs / 1000);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return hours === 0
    ? `${String(minutes)}:${seconds}`
    : `${String(hours)}:${String(minutes).padStart(2, "0")}:${seconds}`;
}

/**
 * One line. The row is text the owner can select; its time is the button that seeks. Rows are
 * memoised, so a new current line rerenders two rows, not the whole transcript.
 */
const LineRow = memo(function LineRow({
  line,
  startsTurn,
  speakerClass,
  isCurrent,
  seekLine,
}: {
  readonly line: TranscriptLine;
  readonly startsTurn: boolean;
  readonly speakerClass: string;
  readonly isCurrent: boolean;
  readonly seekLine: (positionMs: number) => void;
}) {
  const clock = clockOf(line.start_ms);
  return (
    <li data-seq={line.seq} aria-current={isCurrent ? "true" : undefined}>
      {startsTurn ? (
        <p className={cn("mt-3 px-2 text-caption font-semibold", speakerClass)}>
          {line.speaker ?? "Unknown speaker"}
        </p>
      ) : null}
      <div
        className={cn(
          "flex w-full gap-3 rounded-sm px-2 py-1 transition-colors duration-(--duration-press)",
          isCurrent && "bg-accent-soft",
        )}
      >
        <button
          type="button"
          aria-label={`Play from ${clock}`}
          onClick={() => {
            seekLine(line.start_ms);
          }}
          className="w-12 shrink-0 rounded-sm pt-px text-left font-mono text-caption text-muted tabular-nums hover:text-ink focus-visible:text-ink"
        >
          {clock}
        </button>
        <span className="min-w-0 flex-1 select-text">{line.text}</span>
      </div>
    </li>
  );
});

/**
 * Follows the current line unless the owner scrolled in the last few seconds. Every way a
 * person scrolls (wheel, touch, keys, a scrollbar drag) counts; the follow's own scroll does not.
 */
function useFollow(scroller: RefObject<HTMLDivElement | null>, currentSeq: number | undefined) {
  const ownScrollAtMs = useRef(0);
  useEffect(() => {
    const element = scroller.current;
    if (element === null) return undefined;
    const pause = () => {
      ownScrollAtMs.current = performance.now();
    };
    const onKey = (event: KeyboardEvent) => {
      if (scrollKeys.has(event.key)) pause();
    };
    // A press on the scrollbar lands on the scroller itself, not on a line inside it. Classic and
    // overlay scrollbars both sit at the right edge, so a press in the left gutter is no scroll.
    const onPointer = (event: PointerEvent) => {
      if (event.target !== element) return;
      const rightPaddingPx = Number.parseFloat(getComputedStyle(element).paddingRight);
      if (event.offsetX >= element.clientWidth - rightPaddingPx) pause();
    };
    element.addEventListener("wheel", pause, { passive: true });
    element.addEventListener("touchmove", pause, { passive: true });
    element.addEventListener("keydown", onKey);
    element.addEventListener("pointerdown", onPointer);
    return () => {
      element.removeEventListener("wheel", pause);
      element.removeEventListener("touchmove", pause);
      element.removeEventListener("keydown", onKey);
      element.removeEventListener("pointerdown", onPointer);
    };
  }, [scroller]);
  useEffect(() => {
    const element = scroller.current;
    if (currentSeq === undefined || element === null) return;
    if (performance.now() - ownScrollAtMs.current < FOLLOW_PAUSE_MS) return;
    // A hidden tab keeps its layout, so measuring it would cost a layout per line for nothing.
    if (!element.checkVisibility({ visibilityProperty: true })) return;
    const row = element.querySelector(`[data-seq="${String(currentSeq)}"]`);
    if (row === null) return;
    const isReduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    // Only the transcript's own scroll box moves. In a short window the page scrolls too, and
    // `scrollIntoView` would push the header out of view on every line, while a scroll of the
    // page does not pause the follow.
    for (const { el, top } of compute(row, { block: "nearest", container: "nearest" })) {
      el.scrollTo({ top, behavior: isReduced ? "auto" : "smooth" });
    }
  }, [scroller, currentSeq]);
}

function Lines({
  lines,
  playback,
  seekLine,
  scroller,
}: {
  readonly lines: readonly TranscriptLine[];
  readonly playback: Playback;
  readonly seekLine: (positionMs: number) => void;
  readonly scroller: RefObject<HTMLDivElement | null>;
}) {
  const currentIndex = useCurrentLineIndex(playback, lines);
  const colours = useMemo(() => speakerColours(lines), [lines]);
  useFollow(scroller, lines[currentIndex]?.seq);
  return (
    <ol className="flex flex-col pb-6">
      {lines.map((line, index) => (
        <LineRow
          key={line.seq}
          line={line}
          // A turn starts where the label changes; labels, not numbers, name the speaker.
          startsTurn={index === 0 || lines[index - 1]?.speaker !== line.speaker}
          speakerClass={line.speaker === null ? "text-muted" : (colours.get(line.speaker) ?? "")}
          isCurrent={index === currentIndex}
          seekLine={seekLine}
        />
      ))}
    </ol>
  );
}

/**
 * The transcript, inside the scroll box `scroller` names. The current line follows `playback`,
 * the call's clock; a click on a line's time hands its position to `seekLine`. Pass a stable
 * `seekLine`, or every row rerenders.
 */
export function Transcript({
  transcript,
  playback,
  seekLine,
  scroller,
}: {
  readonly transcript: WholeTranscript;
  readonly playback: Playback;
  readonly seekLine: (positionMs: number) => void;
  readonly scroller: RefObject<HTMLDivElement | null>;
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
        <Lines lines={shown} playback={playback} seekLine={seekLine} scroller={scroller} />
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
