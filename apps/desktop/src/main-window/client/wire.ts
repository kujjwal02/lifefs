// The server's reply shapes for the library, people and media routes, and how each becomes the
// type a screen reads. A field the server does not send yet has `.default(...)`, so the screen
// type holds once the server adds it.
import { z } from "zod";
import type {
  CallMedia,
  ExportedNote,
  MeetingDetail,
  MeetingPage,
  MeetingSpeaker,
  MeetingSummary,
  Note,
  Person,
  TranscriptLine,
  TranscriptPage,
} from "./schema";
import { mediaFile } from "./schema";

const timestamp = z.iso.datetime({ offset: true });

const summaryView = z.object({
  meeting_id: z.string().min(1),
  title: z.string().nullable(),
  started_at: timestamp,
  duration_ms: z.int().nonnegative().nullable(),
});
type SummaryView = z.infer<typeof summaryView>;

export const meetingListView = z.object({
  meetings: z.array(summaryView),
  total_count: z.int().nonnegative(),
});

const noteView = z.object({ revision: z.int().nonnegative(), markdown: z.string() });
export { noteView };

const mediaStateView = z.enum([
  "untracked",
  "stems",
  "finalizing",
  "finalized",
  "archived",
  "purged",
  "finalize_failed",
]);

export const meetingDetailView = z.object({
  meeting: summaryView,
  ended_at: timestamp.nullable(),
  attendees: z.array(z.string()),
  note: noteView.nullable(),
  media: mediaStateView,
  call_id: z.string().nullable().default(null),
  call_folder: z.string().nullable().default(null),
});

export const transcriptPageView = z.object({
  lines: z.array(
    z.object({
      seq: z.int().nonnegative(),
      speaker: z.string(),
      start_ms: z.int().nonnegative(),
      text: z.string(),
    }),
  ),
  offset: z.int().nonnegative(),
  total_lines: z.int().nonnegative(),
});

export const exportView = z.object({ file_path: z.string().min(1) });

export const personView = z.object({
  id: z.string().min(1),
  display_name: z.string().min(1),
  voice: z.discriminatedUnion("state", [
    z.object({ state: z.literal("not_enrolled") }),
    z.object({ state: z.literal("enrolled"), samples: z.int().nonnegative() }),
  ]),
});
export const peopleView = z.array(personView);

const assignmentView = z.discriminatedUnion("identity", [
  z.object({ identity: z.literal("unassigned") }),
  z.object({ identity: z.literal("suggested_person"), person_id: z.string() }),
  z.object({ identity: z.literal("suggested_name"), name: z.string() }),
  z.object({ identity: z.literal("auto_labelled"), person_id: z.string() }),
  z.object({ identity: z.literal("confirmed"), person_id: z.string() }),
  z.object({ identity: z.literal("marked_unknown") }),
]);
type AssignmentView = z.infer<typeof assignmentView>;

const speakerView = z.object({
  speaker: z.int().nonnegative(),
  assignment: assignmentView,
  display_name: z.string().nullable(),
});
export const speakersView = z.array(speakerView);

export const callMediaView = z.object({
  state: mediaStateView.exclude(["untracked"]),
  manifest: z.object({
    files: z.array(mediaFile),
    duration_ms: z.int().nonnegative(),
    video: z.enum(["none", "window", "tab"]),
  }),
});

function summaryOf(view: SummaryView): MeetingSummary {
  const endedAtMs =
    view.duration_ms === null ? null : Date.parse(view.started_at) + view.duration_ms;
  return {
    id: view.meeting_id,
    title: view.title ?? "Untitled meeting",
    started_at: view.started_at,
    ended_at: endedAtMs === null ? null : new Date(endedAtMs).toISOString(),
    // The list reply carries neither; the meeting page reads both from the detail reply.
    attendees: [],
    media: "none",
  };
}

export function meetingPageOf(
  view: z.infer<typeof meetingListView>,
  page: number,
  pageMeetings: number,
): MeetingPage {
  return {
    meetings: view.meetings.map(summaryOf),
    next_page: page * pageMeetings < view.total_count ? page + 1 : null,
  };
}

export function noteOf(view: z.infer<typeof noteView>): Note {
  return { revision: view.revision, markdown: view.markdown };
}

export function meetingDetailOf(view: z.infer<typeof meetingDetailView>): MeetingDetail {
  return {
    ...summaryOf(view.meeting),
    ended_at: view.ended_at,
    attendees: view.attendees,
    media: view.media === "untracked" ? "none" : view.media,
    call_id: view.call_id,
    call_folder: view.call_folder,
    note: view.note === null ? null : noteOf(view.note),
  };
}

/** A steady number for a speaker label, so one speaker keeps one colour across pages. */
function speakerNumberOf(label: string): number {
  let sum = 0;
  for (const character of label) sum += character.codePointAt(0) ?? 0;
  return sum;
}

export function transcriptPageOf(view: z.infer<typeof transcriptPageView>): TranscriptPage {
  const lines = view.lines.map(
    (line): TranscriptLine => ({
      seq: line.seq,
      speaker: line.speaker === "" ? null : speakerNumberOf(line.speaker),
      speaker_name: line.speaker === "" ? null : line.speaker,
      start_ms: line.start_ms,
      text: line.text,
    }),
  );
  const last = lines.at(-1);
  return {
    lines,
    next_after_seq: last !== undefined && last.seq + 1 < view.total_lines ? last.seq : null,
  };
}

export function exportedNoteOf(view: z.infer<typeof exportView>): ExportedNote {
  return { path: view.file_path };
}

export function personOf(view: z.infer<typeof personView>): Person {
  return {
    id: view.id,
    name: view.display_name,
    voice: view.voice.state === "enrolled" ? "enrolled" : "none",
    meeting_count: null,
  };
}

function identityOf(assignment: AssignmentView): Pick<MeetingSpeaker, "identity" | "person_id"> {
  switch (assignment.identity) {
    case "unassigned":
    case "marked_unknown":
      return { identity: assignment.identity, person_id: null };
    case "suggested_name":
      return { identity: "suggested", person_id: null };
    case "suggested_person":
      return { identity: "suggested", person_id: assignment.person_id };
    case "auto_labelled":
    case "confirmed":
      return { identity: assignment.identity, person_id: assignment.person_id };
  }
}

export function speakersOf(view: z.infer<typeof speakersView>): MeetingSpeaker[] {
  return view.map((speaker) => ({
    speaker: speaker.speaker,
    ...identityOf(speaker.assignment),
    name:
      speaker.display_name ??
      (speaker.assignment.identity === "suggested_name" ? speaker.assignment.name : null),
    spoken_ms: null,
  }));
}

export function callMediaOf(view: z.infer<typeof callMediaView>): CallMedia {
  return { state: view.state, manifest: view.manifest };
}
