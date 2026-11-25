import { type AsyncState, AsyncView, cn, durationMs, ease } from "@lifefs/ui";
import { compute } from "compute-scroll-into-view";
import { Fragment, memo, type ReactNode, type RefObject, useEffect, useMemo, useRef } from "react";
import type { WholeTranscript } from "../client/queries";
import type { TranscriptLine } from "../client/schema";
import { type Playback, useCurrentLineIndex } from "./playback";
import type { SegmentFocus } from "./segment-focus";
import { clockOf } from "./call-clock";
import { speakerColours } from "./speaker-colours";
import { type Turn, turnsOf } from "./transcript-turns";

/** After the owner scrolls, the transcript stops following the player for this long. */
const FOLLOW_PAUSE_MS = 3_000;

/** Keys that scroll a focused list: arrows, page keys, Home, End and Space. */
const scrollKeys = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "]);

/** A cited segment starts at this tint and fades to its own background. */
const FLASH_TINT = "color-mix(in oklab, var(--accent) 35%, transparent)";

function isReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Whether an event comes from a segment, whose Space plays it rather than scrolling. */
function isSegment(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && target.dataset["seq"] !== undefined;
}

/**
 * One segment: text the owner can select, which plays from its start on a click, Enter or Space.
 * Segments are memoised on plain values, so a new current line rerenders two of them.
 */
const Segment = memo(function Segment({
  seq,
  text,
  startMs,
  isCurrent,
  seekLine,
}: {
  readonly seq: number;
  readonly text: string;
  readonly startMs: number;
  readonly isCurrent: boolean;
  readonly seekLine: (positionMs: number) => void;
}) {
  return (
    // biome-ignore lint/a11y/useSemanticElements: a <button> breaks text selection and line wrapping inside the paragraph.
    <span
      data-seq={seq}
      role="button"
      tabIndex={0}
      title={`Play from ${clockOf(startMs)}`}
      aria-current={isCurrent ? "true" : undefined}
      onClick={() => {
        // A drag that selects text ends in a click; the owner meant to copy, not to play.
        const selection = window.getSelection();
        if (selection !== null && !selection.isCollapsed && selection.toString() !== "") return;
        seekLine(startMs);
      }}
      onKeyDown={(event) => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        seekLine(startMs);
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

/**
 * One speaker's run of segments. `currentSeqInTurn` is a plain value, so when the current line
 * moves only the turn it leaves and the turn it enters rerender.
 */
const TurnBlock = memo(function TurnBlock({
  turn,
  speakerClass,
  currentSeqInTurn,
  seekLine,
}: {
  readonly turn: Turn;
  readonly speakerClass: string;
  readonly currentSeqInTurn: number | "none";
  readonly seekLine: (positionMs: number) => void;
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
            <Segment
              seq={line.seq}
              text={line.text}
              startMs={line.start_ms}
              isCurrent={line.seq === currentSeqInTurn}
              seekLine={seekLine}
            />
          </Fragment>
        ))}
      </p>
    </li>
  );
});

/**
 * Follows the current segment unless the owner scrolled in the last few seconds. Every way a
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
      if (event.key === " " && isSegment(event.target)) return;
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
    const segment = element.querySelector(`[data-seq="${String(currentSeq)}"]`);
    if (segment === null) return;
    // Only the transcript's own scroll box moves. In a short window the page scrolls too, and
    // `scrollIntoView` would push the header out of view on every line, while a scroll of the
    // page does not pause the follow.
    for (const { el, top } of compute(segment, { block: "nearest", container: "nearest" })) {
      el.scrollTo({ top, behavior: isReducedMotion() ? "auto" : "smooth" });
    }
  }, [scroller, currentSeq]);
}

/**
 * Shows a cited segment: centres it in the transcript's own box and flashes it. The scroll
 * comes from code, so it never pauses the follow.
 */
function useSegmentFocus(scroller: RefObject<HTMLDivElement | null>, focus: SegmentFocus) {
  useEffect(() => {
    let frame = 0;
    const show = (seq: number) => {
      cancelAnimationFrame(frame);
      // The citation switches to the transcript tab, which is laid out on the next render.
      frame = requestAnimationFrame(() => {
        const element = scroller.current;
        const segment = element?.querySelector<HTMLElement>(`[data-seq="${String(seq)}"]`);
        if (segment === null || segment === undefined) return;
        const isReduced = isReducedMotion();
        for (const { el, top } of compute(segment, { block: "center", container: "nearest" })) {
          el.scrollTo({ top, behavior: isReduced ? "auto" : "smooth" });
        }
        // Background, not opacity on an overlay: a segment is an inline span that wraps across
        // lines, and only its own background follows each line box. One keyframe, so the flash
        // ends on the segment's own background, current or not.
        segment.animate([{ backgroundColor: FLASH_TINT, offset: 0 }], {
          duration: durationMs.reveal,
          easing: isReduced ? "steps(1, end)" : `cubic-bezier(${ease.out.join(", ")})`,
        });
      });
    };
    const detach = focus.attach(show);
    return () => {
      cancelAnimationFrame(frame);
      detach();
    };
  }, [scroller, focus]);
}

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
  const currentIndex = useCurrentLineIndex(playback, lines);
  const turns = useMemo(() => turnsOf(lines), [lines]);
  const colours = useMemo(() => speakerColours(lines), [lines]);
  const currentSeq = lines[currentIndex]?.seq;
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
          currentSeqInTurn={
            currentSeq !== undefined &&
            currentIndex >= turn.firstIndex &&
            currentIndex < turn.firstIndex + turn.lines.length
              ? currentSeq
              : "none"
          }
          seekLine={seekLine}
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
