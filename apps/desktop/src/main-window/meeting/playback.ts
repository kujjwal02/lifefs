// The player's position, shared with the transcript. It is a store outside React so a time
// update rerenders the transcript's current line only, never the player.
import { useSyncExternalStore } from "react";

/**
 * Whether the media is under way. `idle` is before the first play and after the end, so a call
 * the owner paused still counts as under way and keeps its now-playing pill.
 */
export type Run = "idle" | "playing" | "paused";

export interface Playback {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly positionMs: () => number;
  readonly run: () => Run;
  /** The player reports where it is. */
  readonly report: (positionMs: number) => void;
  /** The player reports that its media started, paused or ended. */
  readonly reportRun: (run: Run) => void;
  /** The transcript asks the player to jump and play. */
  readonly seek: (positionMs: number) => void;
  /** Moves the player without starting it, as opening a meeting at a line does. */
  readonly cue: (positionMs: number) => void;
  /** Plays from where the media is, as the now-playing pill does. */
  readonly resume: () => void;
  readonly pause: () => void;
  /** The player registers how to move its media; one player per meeting page. */
  readonly attach: (transport: Transport) => () => void;
}

/** How the page moves the media element without holding it. */
export interface Transport {
  /** Moves the element, then plays it or leaves it as it was. */
  readonly jump: (positionMs: number, then: "play" | "stay") => void;
  readonly resume: () => void;
  readonly pause: () => void;
}

export function createPlayback(startMs: number): Playback {
  let positionMs = startMs;
  let run: Run = "idle";
  let transport: Transport | null = null;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of listeners) listener();
  };
  const report = (reportedMs: number) => {
    positionMs = reportedMs;
    notify();
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
    positionMs: () => positionMs,
    run: () => run,
    report,
    reportRun: (reported) => {
      run = reported;
      notify();
    },
    seek: (targetMs) => {
      // With no player (media purged or not on this Mac) the transcript still moves its mark.
      report(targetMs);
      transport?.jump(targetMs, "play");
    },
    cue: (targetMs) => {
      report(targetMs);
      transport?.jump(targetMs, "stay");
    },
    resume: () => {
      transport?.resume();
    },
    pause: () => {
      transport?.pause();
    },
    attach: (attached) => {
      transport = attached;
      return () => {
        if (transport !== attached) return;
        transport = null;
        // A player that leaves takes its media with it, so nothing plays any more.
        run = "idle";
        notify();
      };
    },
  };
}

/** Rereads only when the media starts, pauses or ends, not on every time update. */
export function useRun(playback: Playback): Run {
  return useSyncExternalStore(playback.subscribe, playback.run);
}

/** The position on every time update. Only a small view should read it, such as a clock. */
export function usePositionMs(playback: Playback): number {
  return useSyncExternalStore(playback.subscribe, playback.positionMs);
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
