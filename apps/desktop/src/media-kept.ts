// Why a call's media stays on this Mac, in the words both the meeting page and Settings show:
// a purge that kept the files (decision 79), and a fragment release that kept the video
// fragments or gave up on them (decision 128). The two retry on different rules, so each note
// carries its own next step.
import type {
  CallLocalFiles,
  FragmentsKeptReason,
  KeptFragments,
  PurgeKeptReason,
} from "./server/schema";

function keptReasonText(reason: PurgeKeptReason): string {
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

function fragmentsKeptText(reason: FragmentsKeptReason): string {
  switch (reason) {
    case "not_finalized":
      return "The recording changed after lifefs joined its video.";
    case "call_file_not_regular":
      return "The call's video file is missing or empty.";
    case "call_file_changed":
      return "The call's video file changed after lifefs wrote it.";
    case "no_video_in_call_file":
      return "The call's video file holds no video, yet the recording has some.";
    case "call_file_short":
      return "The call's video file is shorter than the recording.";
    case "fragments_in_manifest":
      return "The Drive archive includes the fragments, so they stay until the recording leaves this Mac.";
    case "unsafe_path":
      return "A video fragment folder holds a link or a folder, so lifefs deleted nothing.";
    case "delete_failed":
      return "macOS refused to delete one of the video fragments.";
    case "local_fault":
      return "This Mac could not read the recording's file list or a video fragment.";
  }
}

/** What a note says stays on this Mac. The purge keeps the whole recording; the fragment release
 * keeps only the video fragments. */
export type KeptSubject = "recording" | "video_fragments";

/** One reason a call's media stays on this Mac, with the Mac's time of the check that kept it. */
export interface KeptNote {
  readonly subject: KeptSubject;
  readonly reason: string;
  /** What happens to the files next. Null for the purge: its schedule and Try again are stated
   * once, above the list. */
  readonly nextStep: string | null;
  readonly keptAt: string;
}

/** Why the last fragment release kept the video fragments. Null: none are kept. */
function fragmentsKeptNote(fragments: KeptFragments): KeptNote | null {
  switch (fragments.state) {
    case "none_kept":
      return null;
    case "retrying":
      return {
        subject: "video_fragments",
        reason: fragmentsKeptText(fragments.reason),
        nextStep: "lifefs tries again six hours after it kept them.",
        keptAt: fragments.kept_at,
      };
    case "gave_up":
      return {
        subject: "video_fragments",
        reason: fragmentsKeptText(fragments.reason),
        nextStep: "lifefs stopped trying. They leave this Mac with the recording.",
        keptAt: fragments.kept_at,
      };
  }
}

/** Every reason the record gives, the purge's first. An empty list: nothing is kept. */
export function keptNotes(localFiles: CallLocalFiles, fragments: KeptFragments): KeptNote[] {
  const notes: KeptNote[] = [];
  if (localFiles.local_files === "kept") {
    notes.push({
      subject: "recording",
      reason: keptReasonText(localFiles.reason),
      nextStep: null,
      keptAt: localFiles.kept_at,
    });
  }
  const fragmentsNote = fragmentsKeptNote(fragments);
  if (fragmentsNote !== null) notes.push(fragmentsNote);
  return notes;
}

/** The reason and the next step as one run of sentences. */
export function keptNoteText(note: KeptNote): string {
  return note.nextStep === null ? note.reason : `${note.reason} ${note.nextStep}`;
}

/** Whether Try again acts on any of these notes: it wakes the media purge only. */
export function hasPurgeNote(notes: readonly KeptNote[]): boolean {
  return notes.some((note) => note.subject === "recording");
}
