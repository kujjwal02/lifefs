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

/** An entrance for a `motion.*` element: where it starts, where it lands, and how it moves. */
export interface MotionPreset {
  readonly initial: { readonly opacity: number };
  readonly animate: { readonly opacity: number };
  readonly transition: Transition;
}

/**
 * Spread one onto a motion element: `<motion.div {...presets.fade} />`.
 * Only opacity moves, so reduced motion needs no other variant.
 */
export const presets = {
  /** Content arrives in place. */
  fade: {
    initial: { opacity: 0 },
    animate: { opacity: 1 },
    transition: transitions.change,
  },
} as const satisfies Record<string, MotionPreset>;
