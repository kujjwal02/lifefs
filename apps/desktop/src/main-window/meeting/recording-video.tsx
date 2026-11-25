// The one `<video>` element that plays a recording, from this Mac or streamed from Drive, wired
// to the page's playback so seeking and the transcript behave the same for both.
import { type RefObject, useEffect, useRef } from "react";
import { reportFailure } from "../app-log";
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
 * Moves the element when the page asks: a link or citation plays from a place, the pill pauses.
 * The caller owns the transport, so it outlives the element: a streamed file remounts its element
 * for a new URL, and the page's playback keeps its run, so the new element plays on.
 */
export function usePlaybackSeek(playback: Playback): RefObject<HTMLVideoElement | null> {
  const element = useRef<HTMLVideoElement | null>(null);
  useEffect(
    () =>
      playback.attach({
        jump: (positionMs, then) => {
          const shown = element.current;
          if (shown === null) return;
          shown.currentTime = positionMs / 1000;
          if (then === "play") startPlaying(shown);
        },
        resume: () => {
          if (element.current !== null) startPlaying(element.current);
        },
        pause: () => {
          element.current?.pause();
        },
      }),
    [playback],
  );
  return element;
}

/** The box a file's element fills, which its skeleton keeps while a stream is asked for. */
export function mediaBoxClass(file: MediaFile): string {
  return file.role === "call_video"
    ? "aspect-video max-h-[42dvh] w-full rounded-md bg-subtle"
    : "h-10 w-full rounded-md bg-subtle";
}

/**
 * Plays `src` on the page's playback, in the element `element` names. It starts where the
 * playback stands, and plays at once when the playback was playing, as after a remount.
 */
export function RecordingVideo({
  src,
  file,
  playback,
  element,
  onUnplayable,
}: {
  readonly src: string;
  readonly file: MediaFile;
  readonly playback: Playback;
  readonly element: RefObject<HTMLVideoElement | null>;
  /** The element could not load or play its file. The caller says what the call does now. */
  readonly onUnplayable: () => void;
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
        // The link or citation that opened the page names where to start, or the last element
        // stopped there.
        event.currentTarget.currentTime = playback.positionMs() / 1000;
        if (playback.run() === "playing") startPlaying(event.currentTarget);
      }}
      onPlay={() => {
        playback.reportRun("playing");
      }}
      onPause={(event) => {
        // An element pauses at its end too, and a finished call is no longer under way.
        playback.reportRun(event.currentTarget.ended ? "idle" : "paused");
      }}
      onError={onUnplayable}
      onTimeUpdate={(event) => {
        playback.report(Math.floor(event.currentTarget.currentTime * 1000));
      }}
    >
      <track kind="captions" />
    </video>
  );
}
