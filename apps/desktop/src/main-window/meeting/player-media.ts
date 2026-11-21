// What the meeting's player shows, from the meeting, its media query and the file asked for. The
// one place that decides it, so the page's clocks and the player never disagree.
import type { UseQueryResult } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { istDate } from "../../format";
import type { PlayedMedia } from "../../gen/bindings";
import { failureMessage } from "../../server/api";
import type { CallMedia, LocalFiles, MediaFile, MeetingDetail } from "../client/schema";
import { mediaUrl } from "../media";
import { type PlayedClock, playedFile } from "./played-file";

/** Files still on this Mac: maybe marked for removal, maybe kept by the last removal check. */
export type PlayableLocalFiles = Exclude<LocalFiles, { local_files: "deleted" }>;

/** What the player can show for a meeting. Exactly one holds. */
export type PlayerMedia =
  | { readonly kind: "loading" }
  | { readonly kind: "failed"; readonly message: string; readonly retry: () => void }
  /** No file to play, and why, in words the owner can act on. */
  | { readonly kind: "absent"; readonly reason: string }
  /** The purge took the files off this Mac. `restore` is null when no Drive copy can return. */
  | { readonly kind: "removed"; readonly reason: string; readonly restore: RestoreTarget | null }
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
    };

export type Playable = Extract<PlayerMedia, { kind: "playable" }>;

/** What the restore from Drive needs, and the read that shows its files once they are back. */
export interface RestoreTarget {
  readonly callFolder: string;
  readonly mediaAt: string;
  readonly onRestored: () => void;
}

const outsideApp = "This page runs outside the lifefs app, so it cannot open call files.";

const notListed = "The recording's files are not listed for this Mac yet.";

/** Where the files are is the fact: a record marked for purge can still be on this Mac. */
function fromCallMedia(
  meeting: MeetingDetail,
  media: CallMedia | null,
  played: PlayedMedia,
  reread: () => void,
): PlayerMedia {
  if (media === null) return { kind: "absent", reason: notListed };
  switch (media.local_files.local_files) {
    case "deleted": {
      const deletedOn = istDate(media.local_files.deleted_at);
      if (media.state === "finalized") {
        return {
          kind: "removed",
          reason: `The recording was removed from this Mac on ${deletedOn}.`,
          restore: null,
        };
      }
      const callFolder = meeting.call_folder;
      return {
        kind: "removed",
        reason: `The recording was removed from this Mac on ${deletedOn}. The Drive archive keeps a copy.`,
        // Outside the app no command can write the call folder.
        restore:
          callFolder !== null && isTauri()
            ? { callFolder, mediaAt: media.media_at, onRestored: reread }
            : null,
      };
    }
    case "on_disk":
    case "delete_due":
    case "kept":
      return fromFilesOnMac(meeting, media.manifest, media.local_files, played);
  }
}

/** The files are still on this Mac: the player plays the one the page asked for. */
function fromFilesOnMac(
  meeting: MeetingDetail,
  manifest: CallMedia["manifest"],
  localFiles: PlayableLocalFiles,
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
  };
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
    case "purge_due":
    case "purge_kept":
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
          return fromCallMedia(meeting, media.data, played, () => void media.refetch());
      }
  }
}
