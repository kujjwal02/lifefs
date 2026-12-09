// What the meeting's player shows, from the meeting, its media query and the file asked for. The
// one place that decides it, so the page's clocks and the player never disagree.
import type { UseQueryResult } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import type { PlayedMedia } from "../../gen/bindings";
import { failureMessage } from "../../server/api";
import type {
  CallMedia,
  DriveCopy,
  ImportedMediaState,
  ImportedRecording,
  KeptFragments,
  LocalFiles,
  MediaFile,
  MeetingDetail,
  StreamTarget,
} from "../client/schema";
import { mediaUrl } from "../media";
import { streamedArchive, streamedImport } from "./drive-stream";
import { type PlayedClock, playedFile, sideWords } from "./played-file";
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

const outsideApp = "This page runs outside the lifefs app, so it cannot open call files.";

const stemsOnly =
  "Meeting Capture kept only each side's audio for this call, with no video. The player plays a call's video.";

function isCallVideo(file: MediaFile): boolean {
  return file.role === "call_video";
}

const notListed = "The recording's files are not listed for this Mac yet.";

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

/** The files are still on this Mac: the player plays the one the page asked for. */
function fromFilesOnMac(
  meeting: MeetingDetail,
  manifest: CallMedia["manifest"],
  localFiles: PlayableLocalFiles,
  keptFragments: KeptFragments,
  removal: Removal,
  played: PlayedMedia,
): PlayerMedia {
  const choice = playedFile(manifest, played);
  if (meeting.call_folder === null) return { kind: "absent", reason: notListed };
  switch (choice.kind) {
    case "recording_empty":
      return { kind: "absent", reason: "The recording has no file to play." };
    case "link_missing":
      return { kind: "link_file_missing", reason: choice.reason, folderName: meeting.call_folder };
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
    localFiles,
    keptFragments,
    removal,
  };
}

/** An imported recording: on this Mac it plays from the app's calls folder, else Drive opens it. */
function fromImported(
  meeting: MeetingDetail,
  state: ImportedMediaState,
  recording: ImportedRecording | null,
  played: PlayedMedia,
): PlayerMedia {
  // The list said the meeting has a recording, so a 404 here means a delete raced it.
  if (recording === null) return { kind: "absent", reason: "This meeting has no recording." };
  switch (state) {
    case "imported_on_mac":
      // mc made no mixed audio, so with no video the call has no one file that plays it whole.
      if (played.file === "folder" && !recording.on_mac.files.some(isCallVideo)) {
        return { kind: "absent", reason: stemsOnly };
      }
      return fromFilesOnMac(
        meeting,
        recording.on_mac,
        { local_files: "on_disk" },
        // lifefs never ran a fragment release on an imported recording.
        { state: "none_kept" },
        "all_media",
        played,
      );
    case "imported_on_drive": {
      if (recording.drive_copies.length === 0 && recording.unreadable_drive_copies.length > 0) {
        return { kind: "absent", reason: unreadableOnDrive };
      }
      const onDrive: DriveFallback = {
        kind: "on_drive",
        reason:
          "Meeting Capture removed this recording from this Mac after it uploaded it to Google Drive.",
        copies: driveLinks(recording.drive_copies),
      };
      return isTauri() ? streamedImport(meeting, recording.drive_copies, played, onDrive) : onDrive;
    }
  }
}

// Meeting Capture recorded these files' Drive ids wrongly, so no link or stream can reach them.
const unreadableOnDrive =
  "Google Drive has this recording, but Meeting Capture saved its Drive address wrongly, so it cannot be opened from here.";

/** The video when Drive has it; otherwise each stem, which mc kept apart for calls with no video. */
function driveLinks(copies: readonly DriveCopy[]): DriveLink[] {
  const video = copies.find((copy) => copy.file.role === "call_video");
  if (video !== undefined) return [{ label: "Open in Drive", url: video.drive_url }];
  return copies.map((copy) => ({ label: stemLabel(copy.file), url: copy.drive_url }));
}

function stemLabel(file: MediaFile): string {
  const side = sideWords(file.role === "local_stem" ? "local" : "remote");
  // Only the video has no segment, and a video copy gets its own label above.
  return file.segment === null
    ? `Open ${side} in Drive`
    : `Open segment ${String(file.segment)} of ${side} in Drive`;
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
