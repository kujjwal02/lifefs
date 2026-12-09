import { Button, Notice, Skeleton } from "@lifefs/ui";
import { useRef, useState } from "react";
import type { Playback } from "./playback";
import type { Playable, PlayerMedia } from "./player-media";
import { DriveNotice, RemovalNote, RemovedNotice, StemNote } from "./player-notes";
import { RecordingVideo, usePlaybackSeek } from "./recording-video";
import { StreamedPlayer } from "./streamed-player";

/** Whether the element could open its file. A missing file shows a reason, not a dead control. */
type ElementState = "openable" | "unplayable";

function MediaElement({
  media,
  playback,
  onPlayWholeCall,
}: {
  readonly media: Playable;
  readonly playback: Playback;
  readonly onPlayWholeCall: () => void;
}) {
  const [state, setState] = useState<ElementState>("openable");
  const { element, metadataLoaded } = usePlaybackSeek(playback);
  if (state === "unplayable") {
    return (
      <Notice>
        This Mac cannot open the recording file. It may have moved or been deleted from the call
        folder.
      </Notice>
    );
  }
  return (
    <div className="flex flex-col gap-1.5">
      <RecordingVideo
        src={media.source}
        file={media.file}
        playback={playback}
        element={element}
        onMetadataLoaded={metadataLoaded}
        onOutcome={(outcome) => {
          switch (outcome) {
            case "loaded":
              return;
            case "failed":
              // A failed element plays nothing, so the call is no longer under way.
              playback.reportRun("idle");
              setState("unplayable");
              return;
          }
        }}
      />
      <StemNote clock={media.clock} onPlayWholeCall={onPlayWholeCall} />
      <RemovalNote
        localFiles={media.localFiles}
        keptFragments={media.keptFragments}
        removal={media.removal}
      />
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
    case "streamed":
      return <StreamedPlayer media={media} playback={playback} focusPlayer={focusPlayer} />;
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
