// Why a call's media stays on this Mac, in the words both the meeting page and Settings show:
// a purge that kept the files (decision 79), and a fragment release that kept the video
// fragments or gave up on them (decision 128).
import type {
  CallMediaView,
  FragmentsKeptReason,
  KeptFragments,
  PurgeKeptReason,
} from "./server/schema";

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

export function fragmentsKeptText(reason: FragmentsKeptReason): string {
  switch (reason) {
    case "not_finalized":
      return "The call's video was not written from its recording files as they are now.";
    case "call_file_not_regular":
      return "The call's video file is missing or empty.";
    case "call_file_changed":
      return "The call's video file changed after lifefs wrote it.";
    case "no_video_in_call_file":
      return "The call's video file holds no video, yet the recording has some.";
    case "call_file_short":
      return "The call's video file is shorter than the recording.";
    case "fragments_in_manifest":
      return "The recording's file list names its video fragments, so its archive keeps them.";
    case "unsafe_path":
      return "A video fragment folder holds a link or a folder, so lifefs deleted nothing.";
    case "delete_failed":
      return "macOS refused to delete one of the video fragments.";
    case "local_fault":
      return "This Mac could not read the recording's file list or a video fragment.";
  }
}

/** One reason a call's media stays on this Mac, with the Mac's time of the check that kept it. */
export interface KeptNote {
  readonly text: string;
  readonly keptAt: string;
}

/** Why the last fragment release kept the video fragments. Null: none are kept. */
export function fragmentsKeptNote(fragments: KeptFragments): KeptNote | null {
  switch (fragments.state) {
    case "none_kept":
      return null;
    case "retrying":
      return {
        text: `Video fragments kept: ${fragmentsKeptText(fragments.reason)} lifefs tries again every six hours.`,
        keptAt: fragments.kept_at,
      };
    case "gave_up":
      return {
        text: `Video fragments kept: ${fragmentsKeptText(fragments.reason)} lifefs stopped trying; they leave this Mac with the recording.`,
        keptAt: fragments.kept_at,
      };
  }
}

/** Every reason the record gives, the purge's first. An empty list: nothing is kept. */
export function keptNotes(view: CallMediaView): KeptNote[] {
  const notes: KeptNote[] = [];
  if (view.local_files === "kept") {
    notes.push({ text: keptReasonText(view.reason), keptAt: view.kept_at });
  }
  const fragments = fragmentsKeptNote(view.kept_fragments);
  if (fragments !== null) notes.push(fragments);
  return notes;
}
