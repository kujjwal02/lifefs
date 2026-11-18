import type { Transition } from "motion/react";

/** Easing curves. Mirrors `--ease-out` and `--ease-sheet` in tokens.css. */
export const ease = {
  out: [0.23, 1, 0.32, 1],
  sheet: [0.32, 0.72, 0, 1],
} as const;

/** Durations in milliseconds. Mirrors the `--duration-*` tokens in tokens.css. */
export const durationMs = {
  /** Hover and press feedback. */
  press: 120,
  /** A control or a list changes state. */
  change: 200,
  /** A panel, sheet or dialog opens. */
  panel: 320,
  /** Content reveals on first load. */
  reveal: 400,
} as const;

export type MotionDuration = keyof typeof durationMs;

const seconds = (duration: MotionDuration): number => durationMs[duration] / 1000;

/** Transitions for Motion props, one per duration token. */
export const transitions = {
  press: { duration: seconds("press"), ease: ease.out },
  change: { duration: seconds("change"), ease: ease.out },
  panel: { duration: seconds("panel"), ease: ease.sheet },
  reveal: { duration: seconds("reveal"), ease: ease.out },
} as const satisfies Record<MotionDuration, Transition>;

/** A complete enter and exit for `motion.*` elements inside `AnimatePresence`. */
export interface MotionPreset {
  readonly initial: { readonly opacity: number; readonly y?: number; readonly scale?: number };
  readonly animate: { readonly opacity: number; readonly y?: number; readonly scale?: number };
  readonly exit: { readonly opacity: number; readonly y?: number; readonly scale?: number };
  readonly transition: Transition;
}

/**
 * Spread one onto a motion element: `<motion.div {...presets.rise} />`.
 * Only opacity and transform move. Under `UiProvider`, reduced motion drops the transform part
 * and keeps the fade.
 */
export const presets = {
  /** Swap content in place. */
  fade: {
    initial: { opacity: 0 },
    animate: { opacity: 1 },
    exit: { opacity: 0 },
    transition: transitions.change,
  },
  /** A row or a card arrives in a list. */
  rise: {
    initial: { opacity: 0, y: 6 },
    animate: { opacity: 1, y: 0 },
    exit: { opacity: 0, y: -4 },
    transition: transitions.change,
  },
  /** A panel slides up from the bottom edge. */
  sheet: {
    initial: { opacity: 0, y: 24 },
    animate: { opacity: 1, y: 0 },
    exit: { opacity: 0, y: 16 },
    transition: transitions.panel,
  },
  /** A small confirmation, such as a completed check. */
  pop: {
    initial: { opacity: 0, scale: 0.92 },
    animate: { opacity: 1, scale: 1 },
    exit: { opacity: 0, scale: 0.96 },
    transition: transitions.change,
  },
} as const satisfies Record<string, MotionPreset>;

/** For `layoutId` transitions between a list row and its detail view. */
export const layoutTransition = transitions.panel;
