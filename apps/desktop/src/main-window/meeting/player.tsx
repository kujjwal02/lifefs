import { Button, Notice, Skeleton } from "@lifefs/ui";
import type { UseQueryResult } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { istDate } from "../../format";
import { failureMessage } from "../../server/api";
import type { PlayedMedia } from "../../gen/bindings";
import type { CallMedia, MediaFile, MeetingDetail } from "../client/schema";
import { reportFailure } from "../app-log";
import { mediaUrl } from "../media";
import type { Playback } from "./playback";
import { type PlayedClock, playedFile } from "./played-file";
import { type PlayableLocalFiles, RemovalNote, StemNote } from "./player-notes";

/** What the player can show for a meeting. Exactly one holds. */
export type PlayerMedia =
  | { readonly kind: "loading" }
  | { readonly kind: "failed"; readonly message: string; readonly retry: () => void }
  /** No file to play, and why, in words the owner can act on. */
  | { readonly kind: "absent"; readonly reason: string }
  /** A link named a file the recording lacks; the whole call can still play. */
  | { readonly kind: "link_file_missing"; readonly reason: string; readonly folderName: string }
  | {
      readonly kind: "playable";
      readonly source: string;
      /** The call folder the file is in, which a switch to the whole call opens. */
      readonly folderName: string;
      readonly file: MediaFile;
      readonly clock: PlayedClock;
      /** `delete_due`: the files are still here, marked for removal from this Mac. */
      readonly localFiles: PlayableLocalFiles;
    };

type Playable = Extract<PlayerMedia, { kind: "playable" }>;

const outsideApp = "This page runs outside the lifefs app, so it cannot open call files.";

const notListed = "The recording's files are not listed for this Mac yet.";

/** Where the files are is the fact: a record marked for purge can still be on this Mac. */
function fromCallMedia(
  meeting: MeetingDetail,
  media: CallMedia | null,
  played: PlayedMedia,
): PlayerMedia {
  if (media === null) return { kind: "absent", reason: notListed };
  switch (media.local_files.local_files) {
    case "deleted": {
      const deletedOn = istDate(media.local_files.deleted_at);
      return {
        kind: "absent",
        reason:
          media.state === "finalized"
            ? `The recording was removed from this Mac on ${deletedOn}.`
            : `The recording was removed from this Mac on ${deletedOn}. The Drive archive keeps a copy.`,
      };
    }
    case "on_disk":
    case "delete_due":
    case "kept": {
      const choice = playedFile(media.manifest, played);
      if (meeting.call_folder === null) return { kind: "absent", reason: notListed };
      switch (choice.kind) {
        case "recording_empty":
          return { kind: "absent", reason: "The recording has no file to play." };
        case "link_missing":
          return {
            kind: "link_file_missing",
            reason: choice.reason,
            folderName: meeting.call_folder,
          };
        case "found":
          break;
      }
      const source = mediaUrl(meeting.call_folder, choice.file.relative_path);
      if (source === null) return { kind: "absent", reason: outsideApp };
      return {
        kind: "playable",
        source,
        folderName: meeting.call_folder,
        file: choice.file,
        clock: choice.clock,
        localFiles: media.local_files.local_files,
      };
    }
  }
}

/** The one player state of a meeting, its media query and the file the page was asked to play. */
export function playerMediaOf(
  meeting: MeetingDetail,
  media: UseQueryResult<CallMedia | null>,
  played: PlayedMedia,
): PlayerMedia {
  switch (meeting.media) {
    case "none":
      return { kind: "absent", reason: "This meeting has no recording." };
    case "stems":
    case "finalizing":
      return {
        kind: "absent",
        reason: "The recording is still being put together. It plays here when that ends.",
      };
    case "finalize_failed":
      return {
        kind: "absent",
        reason: "The recording could not be put together. Retry its job in the inspector.",
      };
    case "finalized":
    case "archived":
    case "purged":
      switch (media.status) {
        case "pending":
          return { kind: "loading" };
        case "error":
          return {
            kind: "failed",
            message: failureMessage(media.error),
            retry: () => void media.refetch(),
          };
        case "success":
          return fromCallMedia(meeting, media.data, played);
      }
  }
}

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
  const element = useRef<HTMLVideoElement | null>(null);
  const [state, setState] = useState<ElementState>("openable");
  useEffect(
    () =>
      playback.attach((positionMs, then) => {
        const shown = element.current;
        if (shown === null) return;
        shown.currentTime = positionMs / 1000;
        // A refused play leaves the element paused at the new place, which its controls show.
        if (then === "play") {
          shown.play().catch(() => {
            reportFailure("play_refused");
          });
        }
      }),
    [playback],
  );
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
    case "link_file_missing":
      return (
        <Notice
          action={
            <Button
              size="sm"
              variant="tinted"
              onClick={() => {
                onPlayWholeCall(media.folderName);
              }}
            >
              Play the whole call
            </Button>
          }
        >
          {media.reason}
        </Notice>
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
