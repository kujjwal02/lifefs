// How the transcript's own scroll box moves: it follows the player, centres a cited segment, and
// keeps a segment the keyboard reached in view.
import { durationMs, ease } from "@lifefs/ui";
import { compute } from "compute-scroll-into-view";
import { type RefObject, useEffect, useRef } from "react";
import type { SegmentFocus } from "./segment-focus";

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
export function isSegment(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && target.dataset["seq"] !== undefined;
}

/** The element of the segment with this `seq` inside `container`, or `null` when not rendered. */
export function segmentElement(container: HTMLElement | null, seq: number): HTMLElement | null {
  return container?.querySelector<HTMLElement>(`[data-seq="${String(seq)}"]`) ?? null;
}

/**
 * Scrolls only the transcript's own box. In a short window the page scrolls too, and
 * `scrollIntoView` would push the header out of view.
 */
export function scrollWithinTranscript(segment: Element, block: "nearest" | "center") {
  const behavior = isReducedMotion() ? "auto" : "smooth";
  for (const { el, top } of compute(segment, { block, container: "nearest" })) {
    el.scrollTo({ top, behavior });
  }
}

/**
 * Follows the current segment unless the owner scrolled in the last few seconds. Every way a
 * person scrolls (wheel, touch, keys, a scrollbar drag) counts; the follow's own scroll does not.
 */
export function useFollow(
  scroller: RefObject<HTMLDivElement | null>,
  currentSeq: number | undefined,
) {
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
    const segment = segmentElement(element, currentSeq);
    if (segment === null) return;
    // A scroll of the page does not pause the follow, so the page must not move with it.
    scrollWithinTranscript(segment, "nearest");
  }, [scroller, currentSeq]);
}

/**
 * Shows a cited segment: centres it in the transcript's own box and flashes it. The scroll
 * comes from code, so it never pauses the follow.
 */
export function useSegmentFocus(scroller: RefObject<HTMLDivElement | null>, focus: SegmentFocus) {
  useEffect(() => {
    let frame = 0;
    const show = (seq: number) => {
      cancelAnimationFrame(frame);
      // The citation switches to the transcript tab, which is laid out on the next render.
      frame = requestAnimationFrame(() => {
        const segment = segmentElement(scroller.current, seq);
        if (segment === null) return;
        scrollWithinTranscript(segment, "center");
        // Background, not opacity on an overlay: a segment is an inline span that wraps across
        // lines, and only its own background follows each line box. One keyframe, so the flash
        // ends on the segment's own background, current or not.
        segment.animate([{ backgroundColor: FLASH_TINT, offset: 0 }], {
          duration: durationMs.reveal,
          easing: isReducedMotion() ? "steps(1, end)" : `cubic-bezier(${ease.out.join(", ")})`,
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
