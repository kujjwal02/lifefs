// What the main window's screens read. `wire.ts` builds these from the generated API types, and
// the mock engine builds them directly. Where a screen type is the server's own, it is an alias.
import type { components } from "@lifefs/api-client";

type Schemas = components["schemas"];

/**
 * The server's `CallMedia` state, and `none` for a meeting with no recording. A listed meeting is
 * never erased: only a purged meeting's media is (decisions 65 and 93), and the library hides it.
 * `imported_on_mac` and `imported_on_drive` name a meeting imported from meeting-capture, whose
 * files the imported recording lists.
 */
export type MediaState =
  | "none"
  | Exclude<Schemas["MediaStateView"], "untracked" | "erase_due" | "erased">;

export interface MeetingSummary {
  readonly id: string;
  /** `null` for an untitled meeting. Show it through `meetingTitle`. */
  readonly title: string | null;
  readonly started_at: string;
  readonly ended_at: string | null;
  readonly attendees: readonly string[];
  readonly media: MediaState;
}

/** What a delete and its undo name: enough to say which meeting went. */
export type DeletedMeeting = Pick<MeetingSummary, "id" | "title">;

export interface MeetingPage {
  readonly meetings: readonly MeetingSummary[];
  /** The page to ask for next; `null` on the last page. */
  readonly next_page: number | null;
}

export interface Note {
  readonly revision: number;
  readonly markdown: string;
}

export interface MeetingDetail extends MeetingSummary {
  readonly call_id: string | null;
  /** The call folder's name on this Mac, as media links carry it. */
  readonly call_folder: string | null;
}

export interface TranscriptLine {
  readonly seq: number;
  /** The speaker's label as the server names it; `null` for a line no speaker turn covers. */
  readonly speaker: string | null;
  /** From the start of the recording. */
  readonly start_ms: number;
  readonly end_ms: number;
  readonly text: string;
}

export interface TranscriptPage {
  readonly lines: readonly TranscriptLine[];
  /** Ask again with this `afterSeq`; `null` on the last page. */
  readonly next_after_seq: number | null;
}

export interface ExportedNote {
  readonly path: string;
}

type VoiceEnrollment = "enrolled" | "none";

export interface Person {
  readonly id: string;
  readonly name: string;
  readonly voice: VoiceEnrollment;
  /** Calls in which a speaker is confirmed or matched by voice as this person. */
  readonly meeting_count: number;
}

export type SpeakerIdentity = "unassigned" | "suggested" | "confirmed" | "marked_unknown";

export interface MeetingSpeaker {
  readonly speaker: number;
  readonly identity: SpeakerIdentity;
  /** The assigned or suggested person; `null` while unassigned or marked unknown. */
  readonly person_id: string | null;
  readonly name: string | null;
  /** How long the speaker spoke, merged speakers included. 0 with no speaker separation. */
  readonly spoken_ms: number;
  /** The line the numbers come from; an assign sends it back so a renumbered list is refused. */
  readonly naming_line: string | null;
}

/** core's `MediaRole`. Tab video is kept as fragments with manifests beside the call video. */
type MediaRole =
  | "call_video"
  | "mixed_audio"
  | "local_stem"
  | "remote_stem"
  | "finalize_record"
  | "video_fragment"
  | "audio_manifest"
  | "video_manifest";

export interface MediaFile {
  readonly role: MediaRole;
  readonly relative_path: string;
  /** A stem file's segment, counted from 1, as core reads it from the name. Null for other files. */
  readonly segment: number | null;
}

export interface MediaManifest {
  readonly files: readonly MediaFile[];
}

/** Whether the call's files are on this Mac. It is the fact the player shows. */
export type LocalFiles = Exclude<
  Schemas["LocalFilesView"],
  { local_files: "erase_due" | "erased" }
>;

/** A meeting imported from meeting-capture with a recording: on this Mac, or only on Drive. */
export type ImportedMediaState = Extract<MediaState, "imported_on_mac" | "imported_on_drive">;

/** The meeting's imported state, or `null` for a captured meeting or one with no recording. */
export function importedStateOf(media: MediaState): ImportedMediaState | null {
  switch (media) {
    case "imported_on_mac":
    case "imported_on_drive":
      return media;
    case "none":
    case "stems":
    case "finalizing":
    case "finalized":
    case "archived":
    case "purge_due":
    case "purge_kept":
    case "purged":
    case "video_purge_due":
    case "video_purge_kept":
    case "video_purged":
    case "finalize_failed":
      return null;
  }
}

/** The last fragment release report that still stands for the call's video (decision 128). */
export type KeptFragments = Schemas["KeptFragmentsView"];

export interface CallMedia {
  readonly state: Exclude<MediaState, "none" | ImportedMediaState>;
  readonly local_files: LocalFiles;
  readonly kept_fragments: KeptFragments;
  readonly manifest: MediaManifest;
  /** The capture end, UTC RFC 3339: with the call folder, it names the record a restore reports. */
  readonly media_at: string;
}

export interface Chat {
  readonly id: string;
}

/** One server-sent event of a chat turn. */
export type ChatEvent = Schemas["AskEvent"];

export type Citation = Schemas["Citation"];

/** One file of an imported recording that only Drive keeps, with the link that opens it. */
export interface DriveCopy {
  readonly file: MediaFile;
  readonly drive_url: string;
}

/** An imported meeting's recording: the files on this Mac, and the files Drive keeps. */
export interface ImportedRecording {
  /** The files on this Mac, in the app's calls folder under the meeting's call folder. */
  readonly on_mac: MediaManifest;
  readonly drive_copies: readonly DriveCopy[];
  /** Drive copies whose id meeting-capture recorded wrongly: they cannot be streamed or opened. */
  readonly unreadable_drive_copies: readonly MediaFile[];
}

// The notes read model and the owner's notes, as the server sends them.
export type CiteView = Schemas["CiteView"];
export type CiteVerdict = Schemas["CiteVerdict"];
export type CommitmentView = Schemas["CommitmentView"];
export type CommitmentStrength = Schemas["CommitmentStrengthView"];
export type ActionItemView = Schemas["ActionItemView"];
export type DecisionView = Schemas["DecisionView"];
export type OpenQuestionView = Schemas["OpenQuestionView"];
export type CaptionFixView = Schemas["CaptionFixView"];
export type NotesBody = Schemas["NotesBody"];
export type QuoteTally = Schemas["QuoteTally"];
export type NotesFailure = Schemas["NotesFailure"];
export type NotesState = Schemas["NotesState"];
export type NotesView = Schemas["NotesView"];
export type OwnerNotesState = Schemas["OwnerNotesState"];
export type OwnerNotesView = Schemas["OwnerNotesView"];

/** One file of a meeting's recording, by its path in the recording's manifest. */
export interface StreamTarget {
  readonly meetingId: string;
  readonly relativePath: string;
}

/**
 * Why a file cannot stream to this app: the server's reason from Drive, or `remote_server` when
 * the server is not on this Mac. The window's CSP lets `<video src>` reach loopback http only, so
 * a remote server's stream would be blocked; the app then asks no ticket.
 */
export type StreamFailure = Schemas["DriveStreamFailure"] | "remote_server";

/** The server's leave to stream one Drive file for ten minutes, or why it gives none. */
export type StreamTicket =
  | {
      readonly kind: "granted";
      readonly ticket: string;
      /** UTC RFC 3339. */
      readonly expiresAt: string;
      /** Absolute: the server base URL with the stream path, ready for `<video src>`. */
      readonly url: string;
    }
  | { readonly kind: "unavailable"; readonly failure: StreamFailure };

/** A renewal keeps the ticket, and so the URL. `gone`: it expired first, so ask a new one. */
export type StreamTicketRenewal =
  | { readonly kind: "renewed"; readonly expiresAt: string }
  | { readonly kind: "gone" };
