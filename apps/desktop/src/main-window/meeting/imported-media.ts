// What the player shows for a recording imported from Meeting Capture: on this Mac it plays from
// the app's calls folder, else Drive opens it.
import { isTauri } from "@tauri-apps/api/core";
import type { PlayedMedia } from "../../gen/bindings";
import type {
  DriveCopy,
  ImportedMediaState,
  ImportedRecording,
  MediaFile,
  MeetingDetail,
} from "../client/schema";
import { streamedImport } from "./drive-stream";
import { fromFilesOnMac } from "./files-on-mac";
import { sideWords } from "./played-file";
import type { DriveFallback, DriveLink, PlayerMedia } from "./player-media";

const stemsOnly =
  "Meeting Capture kept only each side's audio for this call, with no video. The player plays a call's video.";

// Meeting Capture recorded these files' Drive ids wrongly, so no link or stream can reach them.
const unreadableOnDrive =
  "Google Drive has this recording, but Meeting Capture saved its Drive address wrongly, so it cannot be opened from here.";

function isCallVideo(file: MediaFile): boolean {
  return file.role === "call_video";
}

export function fromImported(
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
