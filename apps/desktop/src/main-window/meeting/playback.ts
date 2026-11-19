// The player's position, shared with the transcript. It is a store outside React so a time
// update rerenders the transcript's current line only, never the player.
import { useSyncExternalStore } from "react";

export interface Playback {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly positionMs: () => number;
  /** The player reports where it is. */
  readonly report: (positionMs: number) => void;
  /** The transcript asks the player to jump and play. */
  readonly seek: (positionMs: number) => void;
  /** The player registers how to jump; one player per meeting page. */
  readonly attach: (jump: (positionMs: number) => void) => () => void;
}

export function createPlayback(startMs: number): Playback {
  let positionMs = startMs;
  let jump: ((positionMs: number) => void) | null = null;
  const listeners = new Set<() => void>();
  const report = (reportedMs: number) => {
    positionMs = reportedMs;
    for (const listener of listeners) listener();
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
    positionMs: () => positionMs,
    report,
    seek: (targetMs) => {
      // With no player (media purged or not on this Mac) the transcript still moves its mark.
      report(targetMs);
      jump?.(targetMs);
    },
    attach: (attached) => {
      jump = attached;
      return () => {
        if (jump === attached) jump = null;
      };
    },
  };
}

/** The index of the last line that starts at or before the position; -1 before the first. */
export function currentLineIndex(startsMs: readonly number[], positionMs: number): number {
  let low = 0;
  let high = startsMs.length - 1;
  let found = -1;
  while (low <= high) {
    const middle = Math.floor((low + high) / 2);
    const startMs = startsMs[middle];
    if (startMs !== undefined && startMs <= positionMs) {
      found = middle;
      low = middle + 1;
    } else {
      high = middle - 1;
    }
  }
  return found;
}

/** Rereads only when the current line changes, not on every time update. */
export function useCurrentLineIndex(playback: Playback, startsMs: readonly number[]): number {
  return useSyncExternalStore(playback.subscribe, () =>
    currentLineIndex(startsMs, playback.positionMs()),
  );
}
