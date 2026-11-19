// Replies of the library, people and ask routes, parsed with Zod at the edge. They follow the
// phase 4 route contract; a field the server adds is ignored, a field it drops fails loudly.
import { z } from "zod";

const timestamp = z.iso.datetime({ offset: true });

/** The server's `CallMedia` state, and `none` for a meeting with no recording. */
export const mediaState = z.enum([
  "none",
  "stems",
  "finalizing",
  "finalized",
  "archived",
  "purged",
  "finalize_failed",
]);
export type MediaState = z.infer<typeof mediaState>;

export const meetingSummary = z.object({
  id: z.string().min(1),
  title: z.string(),
  started_at: timestamp,
  ended_at: timestamp.nullable(),
  attendees: z.array(z.string()),
  media: mediaState,
});
export type MeetingSummary = z.infer<typeof meetingSummary>;

export const meetingPage = z.object({
  meetings: z.array(meetingSummary),
  /** The page to ask for next; null on the last page. */
  next_page: z.int().positive().nullable(),
});
export type MeetingPage = z.infer<typeof meetingPage>;

export const note = z.object({
  revision: z.int().nonnegative(),
  markdown: z.string(),
});
export type Note = z.infer<typeof note>;

export const meetingDetail = meetingSummary.extend({
  call_id: z.string().nullable(),
  /** The call folder's name on this Mac, as media links carry it. */
  call_folder: z.string().nullable(),
  note: note.nullable(),
});
export type MeetingDetail = z.infer<typeof meetingDetail>;

export const transcriptLine = z.object({
  seq: z.int().nonnegative(),
  /** The diarised speaker number; null for a line no speaker turn covers. */
  speaker: z.int().nonnegative().nullable(),
  /** The speaker's name when one is assigned. */
  speaker_name: z.string().nullable(),
  /** From the start of the recording. */
  start_ms: z.int().nonnegative(),
  text: z.string(),
});
export type TranscriptLine = z.infer<typeof transcriptLine>;

export const transcriptPage = z.object({
  lines: z.array(transcriptLine),
  /** Ask again with this `after_seq`; null on the last page. */
  next_after_seq: z.int().nonnegative().nullable(),
});
export type TranscriptPage = z.infer<typeof transcriptPage>;

export const exportedNote = z.object({ path: z.string().min(1) });
export type ExportedNote = z.infer<typeof exportedNote>;

export const voiceEnrollment = z.enum(["enrolled", "none"]);
export type VoiceEnrollment = z.infer<typeof voiceEnrollment>;

export const person = z.object({
  id: z.string().min(1),
  name: z.string().min(1),
  voice: voiceEnrollment,
  /** Null until the people route counts a person's meetings. */
  meeting_count: z.int().nonnegative().nullable(),
});
export type Person = z.infer<typeof person>;

/** The server's `SpeakerIdentity`. */
export const speakerIdentity = z.enum([
  "unassigned",
  "suggested",
  "auto_labelled",
  "confirmed",
  "marked_unknown",
]);
export type SpeakerIdentity = z.infer<typeof speakerIdentity>;

export const meetingSpeaker = z.object({
  speaker: z.int().nonnegative(),
  identity: speakerIdentity,
  /** The assigned or suggested person; null while unassigned or marked unknown. */
  person_id: z.string().nullable(),
  name: z.string().nullable(),
  /** Null until the speakers route reports talk time. */
  spoken_ms: z.int().nonnegative().nullable(),
});
export type MeetingSpeaker = z.infer<typeof meetingSpeaker>;

export const mediaRole = z.enum([
  "call_video",
  "mixed_audio",
  "local_stem",
  "remote_stem",
  "finalize_record",
]);
export type MediaRole = z.infer<typeof mediaRole>;

export const mediaFile = z.object({
  role: mediaRole,
  relative_path: z.string().min(1),
  bytes: z.int().nonnegative(),
  sha256: z.string(),
});
export type MediaFile = z.infer<typeof mediaFile>;

export const callMedia = z.object({
  state: mediaState,
  manifest: z
    .object({
      files: z.array(mediaFile),
      duration_ms: z.int().nonnegative(),
      video: z.enum(["none", "window", "tab"]),
    })
    .nullable(),
});
export type CallMedia = z.infer<typeof callMedia>;

export const chat = z.object({ id: z.string().min(1) });
export type Chat = z.infer<typeof chat>;

/** One server-sent event of a chat turn. */
export const chatEvent = z.discriminatedUnion("event", [
  z.object({ event: z.literal("delta"), text: z.string() }),
  z.object({ event: z.literal("tool_start"), tool: z.string() }),
  z.object({ event: z.literal("tool_end"), tool: z.string() }),
  z.object({ event: z.literal("message_end") }),
  // The server answers a failed encode with an empty object, so the message may be absent.
  z.object({
    event: z.literal("error"),
    message: z.string().default("The answer stopped. Ask again."),
  }),
]);
export type ChatEvent = z.infer<typeof chatEvent>;

export const meetingSpeakers = z.array(meetingSpeaker);
export const people = z.array(person);
