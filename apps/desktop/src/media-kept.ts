// Why the media purge kept a call's files on this Mac (decision 79), in the words both the
// meeting page and Settings show.
import type { PurgeKeptReason } from "./server/schema";

export function keptReasonText(reason: PurgeKeptReason): string {
  switch (reason) {
    case "too_recent":
      return "By this Mac's clock, the call is newer than the time you keep recordings.";
    case "no_archive_folder":
      return "The server names no Google Drive folder for this call, so its copy cannot be checked.";
    case "duplicate_path":
      return "The recording's file list names the same file twice.";
    case "no_media":
      return "The recording's file list holds no media file.";
    case "no_matching_folder":
      return "No single call folder on this Mac holds the recording's files.";
    case "archive_not_verified":
      return "Google Drive does not hold every file of the recording yet.";
    case "job_open":
      return "The call's transcription job has not finished.";
    case "delete_failed":
      return "macOS refused to delete one of the files.";
    case "archive_off":
      return "The copy to Google Drive is off, so the recording's copy cannot be checked.";
    case "drive_needs_consent":
      return "Google Drive needs you to sign in again before the copy can be checked.";
    case "other_drive_folder":
      return "The call folder's archive record names another Google Drive folder.";
    case "local_fault":
      return "This Mac could not read its job queue or the call's archive record.";
    case "unsafe_fragment_path":
      return "A video fragment folder holds a link or a folder, so lifefs deleted nothing.";
  }
}
