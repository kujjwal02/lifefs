// What the meeting's player shows, from the meeting, its media query and the file asked for. The
// one place that decides it, so the page's clocks and the player never disagree.
import type { UseQueryResult } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import type { PlayedMedia } from "../../gen/bindings";
import { failureMessage } from "../../server/api";
import type {
  CallMedia,
  ImportedRecording,
  KeptFragments,
  LocalFiles,
  MediaFile,
  MeetingDetail,
  StreamTarget,
} from "../client/schema";
import { streamedArchive } from "./drive-stream";
import { fromFilesOnMac, notListed } from "./files-on-mac";
import { fromImported } from "./imported-media";
import type { PlayedClock } from "./played-file";
import { type Removal, removalOf } from "./removal";
import type { ShownTimes } from "../../shown-times";

/**
 * Files still on this Mac: maybe marked for removal, maybe kept by the last removal check, maybe
 * the audio alone after the video purge.
 */
export type PlayableLocalFiles = Exclude<LocalFiles, { local_files: "deleted" }>;

/** What the player can show for a meeting. Exactly one holds. */
export type PlayerMedia =
  | { readonly kind: "loading" }
  | { readonly kind: "failed"; readonly message: string; readonly retry: () => void }
  /** No file to play, and why, in words the owner can act on. */
  | { readonly kind: "absent"; readonly reason: string }
  /** The purge took the files off this Mac. `restore` is null when no Drive copy can return. */
  | { readonly kind: "removed"; readonly reason: string; readonly restore: RestoreTarget | null }
  /** meeting-capture's purge took an imported recording off this Mac; Drive keeps the files. */
  | { readonly kind: "on_drive"; readonly reason: string; readonly copies: readonly DriveLink[] }
  /** A link named a file the recording lacks; the whole call can still play. */
  | { readonly kind: "link_file_missing"; readonly reason: string; readonly folderName: string }
  | {
      readonly kind: "playable";
      readonly source: string;
      /** The call folder the file is in, which a switch to the whole call opens. */
      readonly folderName: string;
      readonly file: MediaFile;
      readonly clock: PlayedClock;
      readonly localFiles: PlayableLocalFiles;
      readonly keptFragments: KeptFragments;
      readonly removal: Removal;
    }
  /**
   * Only Drive keeps the file, and the server streams it under a short-lived ticket. When Drive
   * will not stream it, the player shows `fallback`, the state this file had before streaming.
   */
  | {
      readonly kind: "streamed";
      readonly source: "drive";
      readonly target: StreamTarget;
      readonly file: MediaFile;
      readonly clock: PlayedClock;
      readonly fallback: DriveFallback;
    };

export type Playable = Extract<PlayerMedia, { kind: "playable" }>;
export type Streamed = Extract<PlayerMedia, { kind: "streamed" }>;
export type DriveFallback = Extract<PlayerMedia, { kind: "removed" } | { kind: "on_drive" }>;

/** What the restore from Drive needs, and the read that shows its files once they are back. */
export interface RestoreTarget {
  readonly callFolder: string;
  readonly mediaAt: string;
  readonly onRestored: () => void;
}

/** A button that opens one Drive copy in the browser. */
export interface DriveLink {
  readonly label: string;
  readonly url: string;
}

/** Where the files are is the fact: a record marked for purge can still be on this Mac. */
function fromCallMedia(
  meeting: MeetingDetail,
  media: CallMedia | null,
  played: PlayedMedia,
  reread: () => void,
  times: ShownTimes,
): PlayerMedia {
  if (media === null) return { kind: "absent", reason: notListed };
  switch (media.local_files.local_files) {
    case "deleted": {
      const deletedOn = times.date(media.local_files.deleted_at);
      if (media.state === "finalized") {
        return {
          kind: "removed",
          reason: `The recording was removed from this Mac on ${deletedOn}.`,
          restore: null,
        };
      }
      const callFolder = meeting.call_folder;
      const removed: DriveFallback = {
        kind: "removed",
        reason: `The recording was removed from this Mac on ${deletedOn}. The Drive archive keeps a copy.`,
        // Outside the app no command can write the call folder.
        restore:
          callFolder !== null && isTauri()
            ? { callFolder, mediaAt: media.media_at, onRestored: reread }
            : null,
      };
      // Outside the app no request reaches the server that streams Drive.
      return isTauri() ? streamedArchive(meeting, media.manifest, played, removed) : removed;
    }
    case "video_deleted":
      // The video purge (decision 112) took only the call's video, so the audio plays from here.
      return fromFilesOnMac(
        meeting,
        withoutCallVideo(media.manifest),
        media.local_files,
        media.kept_fragments,
        removalOf(media.state),
        played,
      );
    case "on_disk":
    case "delete_due":
    case "kept":
      return fromFilesOnMac(
        meeting,
        media.manifest,
        media.local_files,
        media.kept_fragments,
        removalOf(media.state),
        played,
      );
  }
}

function withoutCallVideo(manifest: CallMedia["manifest"]): CallMedia["manifest"] {
  return { ...manifest, files: manifest.files.filter((file) => file.role !== "call_video") };
}

/** The query results the player reads: a captured call's media record, or an imported recording. */
export interface RecordingQueries {
  readonly callMedia: UseQueryResult<CallMedia | null>;
  readonly imported: UseQueryResult<ImportedRecording | null>;
}

/** The player state while a query loads or after it fails, and `shown` of its reply once it holds one. */
function whenLoaded<T>(query: UseQueryResult<T>, shown: (reply: T) => PlayerMedia): PlayerMedia {
  switch (query.status) {
    case "pending":
      return { kind: "loading" };
    case "error":
      return {
        kind: "failed",
        message: failureMessage(query.error),
        retry: () => void query.refetch(),
      };
    case "success":
      return shown(query.data);
  }
}

/** The one player state of a meeting, its media queries and the file the page was asked to play. */
export function playerMediaOf(
  meeting: MeetingDetail,
  queries: RecordingQueries,
  played: PlayedMedia,
  times: ShownTimes,
): PlayerMedia {
  const { callMedia } = queries;
  const state = meeting.media;
  switch (state) {
    case "none":
      return { kind: "absent", reason: "This meeting has no recording." };
    case "imported_on_mac":
    case "imported_on_drive":
      return whenLoaded(queries.imported, (recording) =>
        fromImported(meeting, state, recording, played),
      );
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
    case "purge_due":
    case "purge_kept":
    case "purged":
    case "video_purge_due":
    case "video_purge_kept":
    case "video_purged":
      return whenLoaded(callMedia, (media) =>
        fromCallMedia(meeting, media, played, () => void callMedia.refetch(), times),
      );
  }
}
