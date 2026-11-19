// The synthetic meetings, people and transcript of `?scenario=populated`. Every name is an
// example.
import type { CallMedia, MeetingDetail, MeetingSpeaker, Person, TranscriptLine } from "./schema";

function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000).toISOString();
}

const DAY_MINUTES = 24 * 60;

function meeting(
  id: string,
  title: string,
  startedMinutesAgo: number,
  lengthMinutes: number,
  attendees: string[],
  media: MeetingDetail["media"],
): MeetingDetail {
  return {
    id,
    title,
    started_at: minutesAgo(startedMinutesAgo),
    ended_at: minutesAgo(startedMinutesAgo - lengthMinutes),
    attendees,
    media,
    call_id: media === "none" ? null : `call-${id}`,
    call_folder: media === "none" ? null : `2026-11-19-${id}`,
    note: {
      revision: 3,
      markdown: `# ${title}\n\n## Summary\n\nThe group agreed the release date and split the open work.\n\n## Actions\n\n- Priya sends the revised plan by Friday.\n- Arjun checks the vendor quote.\n`,
    },
  };
}

export function mockMeetings(): MeetingDetail[] {
  return [
    meeting("weekly-sync", "Weekly sync", 90, 42, ["Priya", "Arjun", "Meera"], "finalized"),
    meeting("vendor-renewal", "Vendor call · renewal", 200, 25, ["Arjun"], "finalizing"),
    meeting("one-on-one", "1:1 Priya", DAY_MINUTES + 60, 30, ["Priya"], "archived"),
    meeting(
      "design-review",
      "Design review",
      2 * DAY_MINUTES + 120,
      55,
      ["Meera", "Kabir"],
      "finalized",
    ),
    meeting(
      "hiring-debrief",
      "Hiring loop debrief",
      3 * DAY_MINUTES,
      35,
      ["Kabir", "Priya"],
      "purged",
    ),
    meeting("standup", "Standup", 9 * DAY_MINUTES, 9, [], "none"),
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

export function mockSpeakers(): MeetingSpeaker[] {
  return [
    {
      speaker: 0,
      identity: "confirmed",
      person_id: "person-priya",
      name: "Priya",
      spoken_ms: 612_000,
    },
    {
      speaker: 1,
      identity: "suggested",
      person_id: "person-arjun",
      name: "Arjun",
      spoken_ms: 431_000,
    },
    { speaker: 2, identity: "unassigned", person_id: null, name: null, spoken_ms: 96_000 },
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

/** 120 lines, one each 6 s, so paging and the synced scroll both show. */
export function mockTranscript(): TranscriptLine[] {
  const speakers = mockSpeakers();
  return Array.from({ length: 120 }, (_unused, seq): TranscriptLine => {
    const speaker = speakers[seq % speakers.length];
    return {
      seq,
      speaker: speaker?.speaker ?? null,
      speaker_name: speaker?.name ?? null,
      start_ms: seq * 6_000,
      text: SPOKEN[seq % SPOKEN.length] ?? "",
    };
  });
}

export function mockCallMedia(state: CallMedia["state"]): CallMedia {
  return {
    state,
    manifest:
      state === "finalized"
        ? {
            files: [
              { role: "call_video", relative_path: "call.mp4", bytes: 48_000_000, sha256: "" },
              { role: "mixed_audio", relative_path: "call.m4a", bytes: 6_000_000, sha256: "" },
            ],
            duration_ms: 720_000,
            video: "window",
          }
        : null,
  };
}
