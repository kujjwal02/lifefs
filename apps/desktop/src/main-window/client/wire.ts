// How each generated API reply becomes the type a screen reads. The replies come from the
// generated client, so they are trusted; only the parts the API leaves untyped are parsed here.
import type { components } from "@lifefs/api-client";
import { z } from "zod";
import { ServerFailure } from "../../server/api";
import type {
  CallMedia,
  ChatEvent,
  DriveCopy,
  LocalFiles,
  ExportedNote,
  ImportedRecording,
  MediaFile,
  MediaManifest,
  MediaState,
  MeetingDetail,
  MeetingPage,
  MeetingSpeaker,
  MeetingSummary,
  Note,
  Person,
  StreamTicket,
  TranscriptPage,
} from "./schema";

type Schemas = components["schemas"];

const erasedMedia = "The server listed a deleted meeting's media.";

function recordStateOf(state: Schemas["CallMediaView"]["state"]): CallMedia["state"] {
  switch (state) {
    case "erase_due":
    case "erased":
      throw new ServerFailure("bad_reply", erasedMedia);
    case "stems":
    case "finalizing":
    case "finalized":
    case "archived":
    case "purge_due":
    case "purge_kept":
    case "purged":
    case "finalize_failed":
      return state;
  }
}

function mediaStateOf(view: Schemas["MediaStateView"]): MediaState {
  switch (view) {
    case "untracked":
      return "none";
    case "imported_on_mac":
    case "imported_on_drive":
      return view;
    case "stems":
    case "finalizing":
    case "finalized":
    case "archived":
    case "purge_due":
    case "purge_kept":
    case "purged":
    case "finalize_failed":
    case "erase_due":
    case "erased":
      return recordStateOf(view);
  }
}

function localFilesOf(view: Schemas["LocalFilesView"]): LocalFiles {
  switch (view.local_files) {
    case "erase_due":
    case "erased":
      throw new ServerFailure("bad_reply", erasedMedia);
    case "on_disk":
      return { local_files: "on_disk" };
    case "delete_due":
      return { local_files: "delete_due", marked_at: view.marked_at };
    case "kept":
      return {
        local_files: "kept",
        marked_at: view.marked_at,
        reason: view.reason,
        kept_at: view.kept_at,
      };
    case "deleted":
      return { local_files: "deleted", deleted_at: view.deleted_at };
  }
}

function summaryOf(view: Schemas["MeetingSummaryView"]): MeetingSummary {
  return {
    id: view.meeting_id,
    title: view.title ?? null,
    started_at: view.started_at,
    ended_at: view.ended_at ?? null,
    attendees: view.attendees,
    media: mediaStateOf(view.media),
  };
}

export function meetingPageOf(
  view: Schemas["MeetingListView"],
  page: number,
  pageMeetings: number,
): MeetingPage {
  return {
    meetings: view.meetings.map(summaryOf),
    next_page: page * pageMeetings < view.total_count ? page + 1 : null,
  };
}

export function noteOf(view: Schemas["NoteView"]): Note {
  return { revision: view.revision, markdown: view.markdown };
}

export function meetingDetailOf(view: Schemas["MeetingDetailView"]): MeetingDetail {
  return {
    ...summaryOf(view.meeting),
    call_id: view.call_id ?? null,
    call_folder: view.call_folder ?? null,
  };
}

export function transcriptPageOf(view: Schemas["TranscriptPageView"]): TranscriptPage {
  const lines = view.lines.map((line) => ({
    seq: line.seq,
    speaker: line.speaker === "" ? null : line.speaker,
    start_ms: line.start_ms,
    end_ms: line.end_ms,
    text: line.text,
  }));
  const last = lines.at(-1);
  return {
    lines,
    next_after_seq: last !== undefined && last.seq + 1 < view.total_lines ? last.seq : null,
  };
}

export function exportedNoteOf(view: Schemas["ExportView"]): ExportedNote {
  return { path: view.file_path };
}

export function personOf(view: Schemas["PersonView"]): Person {
  return {
    id: view.id,
    name: view.display_name,
    voice: view.voice.state === "enrolled" ? "enrolled" : "none",
    meeting_count: view.meeting_count,
  };
}

function identityOf(
  assignment: Schemas["AssignmentView"],
): Pick<MeetingSpeaker, "identity" | "person_id"> {
  switch (assignment.identity) {
    case "unassigned":
    case "marked_unknown":
      return { identity: assignment.identity, person_id: null };
    case "suggested_name":
      return { identity: "suggested", person_id: null };
    case "suggested_person":
      return { identity: "suggested", person_id: assignment.person_id };
    case "confirmed":
      return { identity: assignment.identity, person_id: assignment.person_id };
  }
}

export function speakerOf(view: Schemas["SpeakerView"]): MeetingSpeaker {
  return {
    speaker: view.speaker,
    spoken_ms: view.spoken_ms,
    naming_line: view.naming_line ?? null,
    ...identityOf(view.assignment),
    name:
      view.display_name ??
      (view.assignment.identity === "suggested_name" ? view.assignment.name : null),
  };
}

// The API types the manifest as an open object (it is core's `MediaManifest` stored as JSON),
// so it is the one part of a media reply parsed here. Only the fields the player reads are
// checked, so a change elsewhere in the manifest does not stop playback.
const manifest = z.object({
  files: z.array(
    z.object({
      role: z.enum([
        "call_video",
        "mixed_audio",
        "local_stem",
        "remote_stem",
        "finalize_record",
        "video_fragment",
        "audio_manifest",
        "video_manifest",
      ]),
      relative_path: z.string().min(1),
      // Core leaves the field out for a file that is no stem.
      segment: z
        .int()
        .positive()
        .optional()
        .transform((segment) => segment ?? null),
    }),
  ),
}) satisfies z.ZodType<MediaManifest>;

export function callMediaOf(view: Schemas["CallMediaView"]): CallMedia {
  const parsed = manifest.safeParse(view.manifest);
  if (!parsed.success) {
    throw new ServerFailure("bad_reply", "The call's media manifest is not one this app reads.");
  }
  return {
    state: recordStateOf(view.state),
    local_files: localFilesOf(view),
    manifest: parsed.data,
    media_at: view.media_at,
  };
}

function importedFileOf(view: Schemas["ImportedFileView"]): MediaFile {
  return { role: view.role, relative_path: view.relative_path, segment: view.segment ?? null };
}

export function importedRecordingOf(view: Schemas["ImportedRecordingView"]): ImportedRecording {
  const onMac: MediaFile[] = [];
  const driveCopies: DriveCopy[] = [];
  for (const file of view.files) {
    switch (file.place.kind) {
      case "mac":
        onMac.push(importedFileOf(file));
        break;
      case "drive":
        driveCopies.push({ file: importedFileOf(file), drive_url: file.place.drive_url });
        break;
      case "mac_and_drive":
        onMac.push(importedFileOf(file));
        driveCopies.push({ file: importedFileOf(file), drive_url: file.place.drive_url });
        break;
    }
  }
  return { on_mac: { files: onMac }, drive_copies: driveCopies };
}

/** `baseUrl` is the server's; the reply names only the server-relative stream path. */
export function streamTicketOf(view: Schemas["StreamTicketReply"], baseUrl: string): StreamTicket {
  switch (view.kind) {
    case "granted":
      return {
        kind: "granted",
        ticket: view.ticket,
        expiresAt: view.expires_at,
        url: `${baseUrl.replace(/\/+$/, "")}${view.stream_path}?ticket=${encodeURIComponent(view.ticket)}`,
      };
    case "unavailable":
      return { kind: "unavailable", failure: view.failure };
  }
}

const citation = z.object({ meeting_id: z.string(), seq: z.int().nonnegative() });

// A turn streams over SSE, outside the generated client, so each event's data is parsed. The
// schema is checked against the generated `AskEvent`, so a server rename fails the typecheck.
const askEvent = z.discriminatedUnion("type", [
  z.object({ type: z.literal("delta"), text: z.string() }),
  z.object({ type: z.literal("tool_start"), tool: z.string() }),
  z.object({
    type: z.literal("tool_end"),
    tool: z.string(),
    outcome: z.enum(["succeeded", "failed"]),
  }),
  z.object({
    type: z.literal("message_end"),
    citations: z.array(citation),
    dropped_citation_count: z.int().nonnegative(),
  }),
  z.object({ type: z.literal("error"), code: z.string(), message: z.string() }),
]) satisfies z.ZodType<ChatEvent>;

/**
 * The data of one SSE event as a chat event. Keep-alives are SSE comments, which the parser
 * never hands on, so any data that is not a known event means the server and app disagree.
 */
export function chatEventOf(data: string): ChatEvent {
  const parsed = askEvent.safeParse(jsonOf(data));
  if (!parsed.success) {
    throw new ServerFailure("bad_reply", "The server sent a chat event this app does not know.");
  }
  return parsed.data;
}

function jsonOf(data: string): unknown {
  try {
    return JSON.parse(data);
  } catch {
    throw new ServerFailure("bad_reply", "The server sent a chat event that is not JSON.");
  }
}
