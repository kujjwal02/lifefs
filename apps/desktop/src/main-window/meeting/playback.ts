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
  /** Moves the player without starting it, as opening a meeting at a line does. */
  readonly cue: (positionMs: number) => void;
  /** The player registers how to jump; one player per meeting page. */
  readonly attach: (jump: Jump) => () => void;
}

/** Moves the media element, then plays it or leaves it as it was. */
type Jump = (positionMs: number, then: "play" | "stay") => void;

export function createPlayback(startMs: number): Playback {
  let positionMs = startMs;
  let jump: Jump | null = null;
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
      jump?.(targetMs, "play");
    },
    cue: (targetMs) => {
      report(targetMs);
      jump?.(targetMs, "stay");
    },
    attach: (attached) => {
      jump = attached;
      return () => {
        if (jump === attached) jump = null;
      };
    },
  };
}

/** Where one transcript line sits on the recording. */
interface LineSpan {
  readonly start_ms: number;
  readonly end_ms: number;
}

/**
 * The index of the line that holds the position: the last one that starts at or before it,
 * while the position is before its end. -1 before the first line and in silence between lines.
 */
function currentLineIndex(spans: readonly LineSpan[], positionMs: number): number {
  let low = 0;
  let high = spans.length - 1;
  let found = -1;
  while (low <= high) {
    const middle = Math.floor((low + high) / 2);
    const span = spans[middle];
    if (span !== undefined && span.start_ms <= positionMs) {
      found = middle;
      low = middle + 1;
    } else {
      high = middle - 1;
    }
  }
  const span = spans[found];
  return span !== undefined && positionMs < span.end_ms ? found : -1;
}

/** Rereads only when the current line changes, not on every time update. */
export function useCurrentLineIndex(playback: Playback, spans: readonly LineSpan[]): number {
  return useSyncExternalStore(playback.subscribe, () =>
    currentLineIndex(spans, playback.positionMs()),
  );
}
