import { Button, Notice, Skeleton } from "@lifefs/ui";
import { useEffect, useRef, useState } from "react";
import { reportFailure } from "../app-log";
import type { Playback } from "./playback";
import type { Playable, PlayerMedia } from "./player-media";
import { DriveNotice, RemovalNote, RestoreNotice, StemNote } from "./player-notes";

/** Whether the element could open its file. A missing file shows a reason, not a dead control. */
type ElementState = "openable" | "unplayable";

/** A refused play leaves the element paused, which its controls show. */
function playElement(shown: HTMLVideoElement) {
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
          if (then === "play") playElement(shown);
        },
        resume: () => {
          if (element.current !== null) playElement(element.current);
        },
        pause: () => {
          element.current?.pause();
        },
      }),
    [playback],
  );
  return element;
}

function MediaElement({
  media,
  playback,
  onPlayWholeCall,
}: {
  readonly media: Playable;
  readonly playback: Playback;
  readonly onPlayWholeCall: () => void;
}) {
  const element = usePlaybackSeek(playback);
  const [state, setState] = useState<ElementState>("openable");
  if (state === "unplayable") {
    return (
      <Notice>
        This Mac cannot open the recording file. It may have moved or been deleted from the call
        folder.
      </Notice>
    );
  }
  const isVideo = media.file.role === "call_video";
  return (
    <div className="flex flex-col gap-1.5">
      {/* A <video> element plays audio files too, so one element serves both. */}
      <video
        ref={element}
        src={media.source}
        controls
        preload="metadata"
        className={
          isVideo ? "max-h-[42dvh] w-full rounded-md bg-subtle" : "h-10 w-full rounded-md bg-subtle"
        }
        onLoadedMetadata={(event) => {
          // The link or citation that opened the page names where to start.
          event.currentTarget.currentTime = playback.positionMs() / 1000;
        }}
        onError={() => {
          setState("unplayable");
        }}
        onPlay={() => {
          playback.reportRun("playing");
        }}
        onPause={(event) => {
          // An element pauses at its end too, and a finished call is no longer under way.
          playback.reportRun(event.currentTarget.ended ? "idle" : "paused");
        }}
        onTimeUpdate={(event) => {
          playback.report(Math.floor(event.currentTarget.currentTime * 1000));
        }}
      >
        <track kind="captions" />
      </video>
      <StemNote clock={media.clock} onPlayWholeCall={onPlayWholeCall} />
      <RemovalNote localFiles={media.localFiles} />
    </div>
  );
}

function LoadFailed({
  message,
  onRetry,
}: {
  readonly message: string;
  readonly onRetry: () => void;
}) {
  return (
    <Notice
      tone="danger"
      action={
        <Button size="sm" variant="tinted" onClick={onRetry}>
          Try again
        </Button>
      }
    >
      The recording did not load. {message}
    </Notice>
  );
}

function RemovedNotice({
  media,
  focusPlayer,
}: {
  readonly media: Extract<PlayerMedia, { kind: "removed" }>;
  readonly focusPlayer: () => void;
}) {
  if (media.restore === null) return <Notice>{media.reason}</Notice>;
  return <RestoreNotice reason={media.reason} target={media.restore} focusPlayer={focusPlayer} />;
}

function LinkFileMissing({
  reason,
  onPlayWholeCall,
}: {
  readonly reason: string;
  readonly onPlayWholeCall: () => void;
}) {
  return (
    <Notice
      action={
        <Button size="sm" variant="tinted" onClick={onPlayWholeCall}>
          Play the whole call
        </Button>
      }
    >
      {reason}
    </Notice>
  );
}

function PlayerBody({
  media,
  playback,
  focusPlayer,
  onPlayWholeCall,
}: {
  readonly media: PlayerMedia;
  readonly playback: Playback;
  readonly focusPlayer: () => void;
  readonly onPlayWholeCall: (folderName: string) => void;
}) {
  switch (media.kind) {
    case "loading":
      return <Skeleton className="h-10 w-full rounded-md" />;
    case "failed":
      return (
        <LoadFailed
          message={media.message}
          onRetry={() => {
            focusPlayer();
            media.retry();
          }}
        />
      );
    case "absent":
      return <Notice>{media.reason}</Notice>;
    case "removed":
      return <RemovedNotice media={media} focusPlayer={focusPlayer} />;
    case "on_drive":
      return <DriveNotice reason={media.reason} copies={media.copies} />;
    case "link_file_missing":
      return (
        <LinkFileMissing
          reason={media.reason}
          onPlayWholeCall={() => {
            onPlayWholeCall(media.folderName);
          }}
        />
      );
    case "playable":
      // A new file is a new element, so its state starts at "openable" again.
      return (
        <MediaElement
          key={media.source}
          media={media}
          playback={playback}
          onPlayWholeCall={() => {
            onPlayWholeCall(media.folderName);
          }}
        />
      );
  }
}

/**
 * The meeting's recording, or one line that says why there is none. `playback` is the clock of
 * the file shown: the page's shared one for the call, a separate one for a stem.
 */
export function Player({
  media,
  playback,
  onPlayWholeCall,
}: {
  readonly media: PlayerMedia;
  readonly playback: Playback;
  readonly onPlayWholeCall: (folderName: string) => void;
}) {
  // Try again and Play the whole call replace the player's content, their own buttons with it,
  // so focus moves to the player, which stays.
  const region = useRef<HTMLDivElement>(null);
  return (
    <div ref={region} tabIndex={-1} role="group" aria-label="Recording">
      <PlayerBody
        media={media}
        playback={playback}
        focusPlayer={() => {
          region.current?.focus();
        }}
        onPlayWholeCall={(folderName) => {
          region.current?.focus();
          onPlayWholeCall(folderName);
        }}
      />
    </div>
  );
}
