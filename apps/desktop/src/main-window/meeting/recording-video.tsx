// The one `<video>` element that plays a recording, from this Mac or streamed from Drive, wired
// to the page's playback so seeking and the transcript behave the same for both.
import { type RefObject, useEffect, useRef } from "react";
import { reportFailure } from "../../shell/webview-failure";
import type { MediaFile } from "../client/schema";
import type { Playback } from "./playback";

/** Starts the element, which may refuse. A refused play leaves it paused, which its controls show. */
function startPlaying(shown: HTMLVideoElement) {
  shown.play().catch((error: unknown) => {
    // A new seek or a pause interrupts a play as AbortError; that is routine, not a refusal.
    if (error instanceof DOMException && error.name === "AbortError") return;
    reportFailure("play_refused");
  });
}

/**
 * What the next element does once it knows its media. A seek that comes while no element is
 * mounted, as while a stream asks for its ticket, plays when the element arrives; otherwise the
 * element plays only when the run was playing.
 */
type StartOnLoad = "as_run_was" | "play";

/** The page's handle on whichever element plays the recording now. */
export interface MediaTransport {
  readonly element: RefObject<HTMLVideoElement | null>;
  /** The element read its media's length, so it can move to where the playback stands. */
  readonly metadataLoaded: (shown: HTMLVideoElement) => void;
}

/**
 * Moves the element when the page asks: a link or citation plays from a place, the pill pauses.
 * The caller owns the transport, so it outlives the element: a streamed file remounts its element
 * for a new URL, and the page's playback keeps its run, so the new element plays on.
 */
export function usePlaybackSeek(playback: Playback): MediaTransport {
  const element = useRef<HTMLVideoElement | null>(null);
  const startOnLoad = useRef<StartOnLoad>("as_run_was");
  useEffect(
    () =>
      playback.attach({
        jump: (positionMs, then) => {
          const shown = element.current;
          if (shown === null) {
            // The playback already holds the position; the next element starts there.
            startOnLoad.current = then === "play" ? "play" : "as_run_was";
            return;
          }
          shown.currentTime = positionMs / 1000;
          if (then === "play") startPlaying(shown);
        },
        resume: () => {
          if (element.current === null) startOnLoad.current = "play";
          else startPlaying(element.current);
        },
        pause: () => {
          startOnLoad.current = "as_run_was";
          element.current?.pause();
        },
      }),
    [playback],
  );
  return {
    element,
    metadataLoaded: (shown) => {
      // The link or citation that opened the page names where to start, or the last element
      // stopped there.
      shown.currentTime = playback.positionMs() / 1000;
      const isPlayAsked = startOnLoad.current === "play";
      startOnLoad.current = "as_run_was";
      if (isPlayAsked || playback.run() === "playing") startPlaying(shown);
    },
  };
}

/** The box a file's element fills, which its skeleton keeps while a stream is asked for. */
export function mediaBoxClass(file: MediaFile): string {
  return file.role === "call_video"
    ? "aspect-video max-h-[42dvh] w-full rounded-md bg-subtle"
    : "h-10 w-full rounded-md bg-subtle";
}

/**
 * What the element found at its URL: media it could play from, or an error. `loaded` comes from
 * `loadeddata`, the first frame, so a URL that answers only the length has not proved itself.
 */
export type ElementOutcome = "loaded" | "failed";

/**
 * Plays `src` on the page's playback, in the element `element` names. It starts where the
 * playback stands, and plays at once when the playback was playing, as after a remount, or when
 * a seek came while no element was mounted.
 */
export function RecordingVideo({
  src,
  file,
  playback,
  element,
  onMetadataLoaded,
  onOutcome,
}: {
  readonly src: string;
  readonly file: MediaFile;
  readonly playback: Playback;
  readonly element: MediaTransport["element"];
  readonly onMetadataLoaded: MediaTransport["metadataLoaded"];
  /** The caller says what the call does now, after a failure most of all. */
  readonly onOutcome: (outcome: ElementOutcome) => void;
}) {
  return (
    // A <video> element plays audio files too, so one element serves both.
    <video
      ref={element}
      src={src}
      controls
      preload="metadata"
      className={mediaBoxClass(file)}
      onLoadedMetadata={(event) => {
        onMetadataLoaded(event.currentTarget);
      }}
      onLoadedData={() => {
        onOutcome("loaded");
      }}
      onPlay={() => {
        playback.reportRun("playing");
      }}
      onPause={(event) => {
        // An element pauses at its end too, and a finished call is no longer under way.
        playback.reportRun(event.currentTarget.ended ? "idle" : "paused");
      }}
      onError={() => {
        onOutcome("failed");
      }}
      onTimeUpdate={(event) => {
        playback.report(Math.floor(event.currentTarget.currentTime * 1000));
      }}
    >
      <track kind="captions" />
    </video>
  );
}
