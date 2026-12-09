// The synthetic meetings, people and transcript of `?scenario=populated`. Every name is an
// example.
import type {
  CallMedia,
  ImportedMediaState,
  ImportedRecording,
  KeptFragments,
  LocalFiles,
  MediaFile,
  MeetingDetail,
  Note,
  MeetingSpeaker,
  Person,
  TranscriptLine,
} from "./schema";

/** Mock ids are UUIDs, as the server's are, so citation marks parse the same. */
export const mockMeetingIds = {
  weeklySync: "5f0c7a52-3b1e-4c8e-9a41-0d6f2b7c9e11",
  vendorRenewal: "8a2d4e61-7c3f-4b5a-8e92-1f4c6d8b0a22",
  oneOnOne: "c3e5f7a9-1b2d-4e6f-8a0c-2e4f6a8c0b33",
  designReview: "0e2a4c6e-8f1b-4d3f-9b5d-3a5c7e9f1c44",
  hiringDebrief: "7b9d1f3a-5c7e-4a9b-8d1f-4b6d8f0a2d55",
  standup: "e4f6a8c0-2d4f-4b6a-9c8e-5c7e9a1b3e66",
  planning: "a1c3e5f7-9b0d-4f2a-8c4e-6d8f0b2c4f77",
  roadmap: "d2f4a6c8-0e1a-4b3c-9d5e-7f9a1c3e5a88",
} as const;

function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000).toISOString();
}

const DAY_MINUTES = 24 * 60;

/** A captured meeting has a call; one with no recording, or one imported from mc, has none. */
function callIdOf(id: string, media: MeetingDetail["media"]): string | null {
  switch (media) {
    case "none":
    case "imported_on_mac":
    case "imported_on_drive":
      return null;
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
      return `call-${id}`;
  }
}

function meeting(
  id: string,
  title: string | null,
  startedMinutesAgo: number,
  lengthMinutes: number,
  attendees: string[],
  media: MeetingDetail["media"],
): MockMeeting {
  return {
    id,
    title,
    started_at: minutesAgo(startedMinutesAgo),
    ended_at: minutesAgo(startedMinutesAgo - lengthMinutes),
    attendees,
    media,
    call_id: callIdOf(id, media),
    call_folder: media === "none" ? null : `2026-11-19-1030-${id.slice(0, 8)}`,
    note: {
      revision: 3,
      markdown: `# ${title ?? "Design review"}\n\n## Summary\n\nThe group agreed the release date and split the open work.\n\n## Actions\n\n- Priya sends the revised plan by Friday.\n- Arjun checks the vendor quote.\n`,
    },
  };
}

/** A meeting with its note: the server keeps them apart, the mock world keeps them together. */
export type MockMeeting = MeetingDetail & { readonly note: Note | null };

export function mockMeetings(): MockMeeting[] {
  const ids = mockMeetingIds;
  const [priya, arjun, meera, kabir] = ["Priya", "Arjun", "Meera", "Kabir"];
  return [
    meeting(ids.weeklySync, "Weekly sync", 90, 42, [priya, arjun, meera], "finalized"),
    meeting(ids.vendorRenewal, "Vendor call · renewal", 200, 25, [arjun], "finalizing"),
    meeting(ids.oneOnOne, "1:1 Priya", DAY_MINUTES + 60, 30, [priya], "purge_kept"),
    meeting(ids.designReview, null, 2 * DAY_MINUTES + 120, 55, [meera, kabir], "finalized"),
    meeting(
      ids.hiringDebrief,
      "Hiring loop debrief",
      3 * DAY_MINUTES,
      35,
      [kabir, priya],
      "purged",
    ),
    meeting(ids.standup, "Standup", 9 * DAY_MINUTES, 9, [], "none"),
    meeting(ids.roadmap, "Roadmap review", 20 * DAY_MINUTES, 40, [meera], "imported_on_mac"),
    meeting(ids.planning, "Quarter planning", 30 * DAY_MINUTES, 48, [arjun], "imported_on_drive"),
  ];
}

export function mockPeople(): Person[] {
  return [
    { id: "person-priya", name: "Priya", voice: "enrolled", meeting_count: 14 },
    { id: "person-arjun", name: "Arjun", voice: "none", meeting_count: 9 },
    { id: "person-meera", name: "Meera", voice: "enrolled", meeting_count: 6 },
    { id: "person-kabir", name: "Kabir", voice: "none", meeting_count: 2 },
  ];
}

/** The one diarization line that numbers the mock meeting's speakers. */
const MOCK_NAMING_LINE = "00000000-0000-4000-8000-0000000000d1";

export function mockSpeakers(): MeetingSpeaker[] {
  return [
    {
      speaker: 0,
      identity: "confirmed",
      person_id: "person-priya",
      name: "Priya",
      spoken_ms: 1_134_000,
      naming_line: MOCK_NAMING_LINE,
    },
    {
      speaker: 1,
      identity: "suggested",
      person_id: "person-arjun",
      name: "Arjun",
      spoken_ms: 642_000,
      naming_line: MOCK_NAMING_LINE,
    },
    {
      speaker: 2,
      identity: "unassigned",
      person_id: null,
      name: null,
      spoken_ms: 48_000,
      naming_line: MOCK_NAMING_LINE,
    },
  ];
}

const SPOKEN = [
  "Let us start with the release date.",
  "The build is ready; the review is what holds it.",
  "Then we move the review to Thursday.",
  "I can take the vendor quote before that.",
  "Good. What is left on the migration?",
  "Two tables, and the backfill needs a dry run.",
];

const LABELS = ["Priya", "Arjun", "Speaker 3"];

/** 120 lines, one each 6 s with a 1 s gap, so paging, silence and the synced scroll all show. */
export function mockTranscript(): TranscriptLine[] {
  return Array.from(
    { length: 120 },
    (_unused, seq): TranscriptLine => ({
      seq,
      speaker: LABELS[Math.floor(seq / 2) % LABELS.length] ?? null,
      start_ms: seq * 6_000,
      end_ms: seq * 6_000 + 5_000,
      text: SPOKEN[seq % SPOKEN.length] ?? "",
    }),
  );
}

/** Where the files are for each state, as the server reports it. */
function mockLocalFiles(state: CallMedia["state"]): LocalFiles {
  switch (state) {
    case "stems":
    case "finalizing":
    case "finalized":
    case "finalize_failed":
    case "archived":
      return { local_files: "on_disk" };
    case "purge_due":
    case "video_purge_due":
      return { local_files: "delete_due", marked_at: minutesAgo(90) };
    case "purge_kept":
    case "video_purge_kept":
      return {
        local_files: "kept",
        marked_at: minutesAgo(90),
        reason: "archive_not_verified",
        kept_at: minutesAgo(30),
      };
    case "purged":
      return { local_files: "deleted", deleted_at: minutesAgo(DAY_MINUTES) };
    case "video_purged":
      return { local_files: "video_deleted", deleted_at: minutesAgo(DAY_MINUTES) };
  }
}

/** A finalized call shows a fragment release that kept the video fragments. */
function mockKeptFragments(state: CallMedia["state"]): KeptFragments {
  switch (state) {
    case "finalized":
      return { state: "retrying", reason: "call_file_changed", kept_at: minutesAgo(45) };
    case "stems":
    case "finalizing":
    case "finalize_failed":
    case "archived":
    case "purge_due":
    case "video_purge_due":
    case "purge_kept":
    case "video_purge_kept":
    case "purged":
    case "video_purged":
      return { state: "none_kept" };
  }
}

export function mockCallMedia(state: CallMedia["state"]): CallMedia {
  return {
    state,
    local_files: mockLocalFiles(state),
    kept_fragments: mockKeptFragments(state),
    media_at: minutesAgo(2 * DAY_MINUTES),
    manifest: {
      files: [
        { role: "call_video", relative_path: "call.mp4", segment: null },
        { role: "mixed_audio", relative_path: "call.m4a", segment: null },
      ],
    },
  };
}

const mockVideo: MediaFile = { role: "call_video", relative_path: "call.mp4", segment: null };

/** A recording imported from mc: its video on this Mac, or only on Drive after mc's purge. */
export function mockImportedRecording(state: ImportedMediaState): ImportedRecording {
  switch (state) {
    case "imported_on_mac":
      return { on_mac: { files: [mockVideo] }, drive_copies: [], unreadable_drive_copies: [] };
    case "imported_on_drive":
      return {
        on_mac: { files: [] },
        drive_copies: [
          { file: mockVideo, drive_url: "https://drive.google.com/file/d/mock-video/view" },
        ],
        unreadable_drive_copies: [],
      };
  }
}
