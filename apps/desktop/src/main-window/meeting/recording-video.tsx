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

/** Moves the element when the page asks: a link or citation plays from a place, the pill pauses. */
function usePlaybackSeek(playback: Playback) {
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

/**
 * Plays `src` on the page's playback. `isPlayingRef` outlives the element: a new stream URL
 * remounts it, and the new element plays on when the old one was playing.
 */
export function RecordingVideo({
  src,
  file,
  playback,
  isPlayingRef,
  onUnplayable,
}: {
  readonly src: string;
  readonly file: MediaFile;
  readonly playback: Playback;
  readonly isPlayingRef: RefObject<boolean>;
  readonly onUnplayable: () => void;
}) {
  const element = usePlaybackSeek(playback);
  const isVideo = file.role === "call_video";
  return (
    // A <video> element plays audio files too, so one element serves both.
    <video
      ref={element}
      src={src}
      controls
      preload="metadata"
      className={
        isVideo ? "max-h-[42dvh] w-full rounded-md bg-subtle" : "h-10 w-full rounded-md bg-subtle"
      }
      onLoadedMetadata={(event) => {
        // The link or citation that opened the page names where to start, or the last element
        // stopped there.
        event.currentTarget.currentTime = playback.positionMs() / 1000;
        if (isPlayingRef.current) startPlaying(event.currentTarget);
      }}
      onPlay={() => {
        isPlayingRef.current = true;
        playback.reportRun("playing");
      }}
      onPause={(event) => {
        isPlayingRef.current = false;
        // An element pauses at its end too, and a finished call is no longer under way.
        playback.reportRun(event.currentTarget.ended ? "idle" : "paused");
      }}
      onError={() => {
        // A failed element plays nothing, so the call is no longer under way.
        playback.reportRun("idle");
        onUnplayable();
      }}
      onTimeUpdate={(event) => {
        playback.report(Math.floor(event.currentTarget.currentTime * 1000));
      }}
    >
      <track kind="captions" />
    </video>
  );
}
