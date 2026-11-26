// The library over the mock engine, for `?scenario=` in a dev build. Only `mock-backends.ts`
// imports it.
import {
  createMockEngine,
  type DataScenario,
  MockError,
  type MockHandlers,
  type Scenario,
} from "@lifefs/ui/mock";
import { ServerFailure } from "../../server/api";
import type { LibraryApi, LibraryClient, LibraryOperations, SendTurn } from "./api";
import {
  mockCallMedia,
  mockImportedRecording,
  mockMeetingIds,
  type MockMeeting,
  mockMeetings,
  mockPeople,
  mockSpeakers,
  mockTranscript,
} from "./mock-world";
import { mockOwnerNotes, notesHandlers } from "./mock-notes";
import { peopleHandlers } from "./mock-people";
import {
  importedStateOf,
  type MeetingSpeaker,
  type OwnerNotesState,
  type Person,
  type TranscriptLine,
} from "./schema";

/** A short synthetic clip, so a design review sees the streaming player play without Drive. */
const STREAM_SAMPLE_URL = new URL("./mock-stream-sample.mp4", import.meta.url).href;
/** A mock ticket lasts as the server's does. */
const TICKET_LIFETIME_MS = 10 * 60 * 1000;

const PAGE_MEETINGS = 4;
const PAGE_LINES = 50;

/** The library one mock engine holds. Handlers replace its lists; the transcript never changes. */
interface MockLibrary {
  meetings: MockMeeting[];
  /** Deleted meetings, which a restore puts back. */
  deleted: MockMeeting[];
  people: Person[];
  speakers: MeetingSpeaker[];
  ownerNotes: Map<string, OwnerNotesState>;
  readonly transcript: readonly TranscriptLine[];
}

type MeetingOperation =
  | "meetings"
  | "meeting"
  | "meetingForCall"
  | "transcript"
  | "deleteMeeting"
  | "restoreMeeting";

type MediaOperation = "callMedia" | "importedRecording" | "streamTicket" | "renewStreamTicket";

type NoteOperation = "note" | "exportNote";

/** Finds the one meeting that matches, as a server read does: no match is `not_found`. */
function meetingFinder(library: MockLibrary) {
  return (matches: (meeting: MockMeeting) => boolean): MockMeeting => {
    const meeting = library.meetings.find(matches);
    if (meeting === undefined) throw new MockError("not_found", "No such meeting.");
    return meeting;
  };
}

function noteHandlers(library: MockLibrary): Pick<MockHandlers<LibraryOperations>, NoteOperation> {
  const found = meetingFinder(library);
  return {
    note: ({ meetingId }) => {
      const { note } = found((meeting) => meeting.id === meetingId);
      if (note === null) throw new MockError("not_found", "This meeting has no note yet.");
      return note;
    },
    exportNote: ({ meetingId }) => ({
      path: `/Users/you/Documents/lifefs/Meetings/2026/11/${meetingId}.md`,
    }),
  };
}

function meetingHandlers(
  library: MockLibrary,
): Pick<MockHandlers<LibraryOperations>, MeetingOperation> {
  const { transcript } = library;
  const found = meetingFinder(library);
  return {
    meetings: ({ page, query }) => {
      const matching = library.meetings.filter((meeting) =>
        (meeting.title ?? "").toLowerCase().includes(query.toLowerCase()),
      );
      const start = (page - 1) * PAGE_MEETINGS;
      return {
        meetings: matching.slice(start, start + PAGE_MEETINGS),
        next_page: start + PAGE_MEETINGS < matching.length ? page + 1 : null,
      };
    },
    meeting: ({ meetingId }) => found((meeting) => meeting.id === meetingId),
    meetingForCall: ({ folderName }) => found((meeting) => meeting.call_folder === folderName),
    transcript: ({ afterSeq }) => {
      const start = afterSeq === null ? 0 : afterSeq + 1;
      const lines = transcript.slice(start, start + PAGE_LINES);
      const last = lines.at(-1);
      return {
        lines,
        next_after_seq:
          last !== undefined && start + PAGE_LINES < transcript.length ? last.seq : null,
      };
    },
    deleteMeeting: ({ meetingId }) => {
      const deleted = library.meetings.filter((meeting) => meeting.id === meetingId);
      library.deleted = [...library.deleted, ...deleted];
      library.meetings = library.meetings.filter((meeting) => meeting.id !== meetingId);
      return null;
    },
    restoreMeeting: ({ meetingId }) => {
      const restored = library.deleted.find((meeting) => meeting.id === meetingId);
      if (restored === undefined) throw new MockError("not_found", "No such deleted meeting.");
      library.deleted = library.deleted.filter((meeting) => meeting !== restored);
      library.meetings = [...library.meetings, restored].toSorted((left, right) =>
        right.started_at.localeCompare(left.started_at),
      );
      return null;
    },
  };
}

function mediaHandlers(
  library: MockLibrary,
): Pick<MockHandlers<LibraryOperations>, MediaOperation> {
  const found = meetingFinder(library);
  return {
    callMedia: ({ callId }) => {
      const { media } = found((meeting) => meeting.call_id === callId);
      switch (media) {
        case "none":
        case "imported_on_mac":
        case "imported_on_drive":
          throw new MockError("not_found", "This call has no media record.");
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
          return mockCallMedia(media);
      }
    },
    importedRecording: ({ meetingId }) => {
      const { media } = found((meeting) => meeting.id === meetingId);
      const state = importedStateOf(media);
      if (state === null) {
        throw new MockError("not_found", "The meeting has no imported recording.");
      }
      return mockImportedRecording(state);
    },
    // An imported meeting streams the sample clip; a purged archive shows the Drive fallback.
    streamTicket: ({ meetingId }) => {
      const { media } = found((meeting) => meeting.id === meetingId);
      if (media !== "imported_on_drive") return { kind: "unavailable", failure: "not_found" };
      const expiresAt = new Date(Date.now() + TICKET_LIFETIME_MS).toISOString();
      return { kind: "granted", ticket: "mock-ticket", expiresAt, url: STREAM_SAMPLE_URL };
    },
    renewStreamTicket: () => ({
      kind: "renewed",
      expiresAt: new Date(Date.now() + TICKET_LIFETIME_MS).toISOString(),
    }),
  };
}

/** Chats whose turn was asked to stop. The stream ends such a turn as the server does. */
const stoppedChats = new Set<string>();

function handlers(scenario: DataScenario): MockHandlers<LibraryOperations> {
  const isPopulated = scenario === "populated";
  const library: MockLibrary = {
    meetings: isPopulated ? mockMeetings() : [],
    deleted: [],
    people: isPopulated ? mockPeople() : [],
    speakers: isPopulated ? mockSpeakers() : [],
    ownerNotes: isPopulated ? mockOwnerNotes() : new Map<string, OwnerNotesState>(),
    transcript: isPopulated ? mockTranscript() : [],
  };
  return {
    ...meetingHandlers(library),
    ...mediaHandlers(library),
    ...noteHandlers(library),
    ...notesHandlers(library),
    ...peopleHandlers(library),
    createChat: () => ({ id: crypto.randomUUID() }),
    cancelTurn: ({ chatId }) => {
      stoppedChats.add(chatId);
      return "stopping" as const;
    },
  };
}

const CITED = mockMeetingIds.weeklySync;
const MOCK_ANSWER = [
  "The release moved to Thursday ",
  `[meeting:${CITED}:seq:2]. `,
  "Arjun took the vendor quote ",
  `[meeting:${CITED}:seq:3].`,
];
const MOCK_DELTA_MS = 180;

/** Streams a fixed answer with two citations, slowly enough to show the running state. */
const mockSendTurn: SendTurn = async ({ chatId }, onEvent, signal) => {
  const wait = () =>
    new Promise<void>((resolve) => {
      setTimeout(resolve, MOCK_DELTA_MS);
    });
  onEvent({ type: "tool_start", tool: "search_meetings" });
  await wait();
  onEvent({ type: "tool_end", tool: "search_meetings", outcome: "succeeded" });
  for (const text of MOCK_ANSWER) {
    if (signal.aborted) return;
    if (stoppedChats.delete(chatId)) {
      onEvent({ type: "error", code: "cancelled", message: "The turn was stopped." });
      return;
    }
    onEvent({ type: "delta", text });
    await wait();
  }
  if (signal.aborted) return;
  onEvent({
    type: "message_end",
    citations: [
      { meeting_id: CITED, seq: 2 },
      { meeting_id: CITED, seq: 3 },
    ],
    dropped_citation_count: 0,
  });
};

/** The screens read `ServerFailure`, so the engine's failures arrive as the HTTP client's do. */
function asServerFailure(error: unknown): never {
  if (!(error instanceof MockError)) throw error;
  switch (error.code) {
    case "not_found":
      throw new ServerFailure("not_found", error.message);
    case "unavailable":
      throw new ServerFailure("unreachable", error.message);
    case "conflict":
    case "invalid":
      throw new ServerFailure("bad_reply", error.message);
  }
}

function mockLibraryApi(scenario: Scenario): LibraryApi {
  const engine = createMockEngine<LibraryOperations>({ scenario, handlers, latencyMs: 120 });
  const call =
    <Name extends keyof LibraryOperations>(name: Name) =>
    (params: LibraryOperations[Name]["params"], signal?: AbortSignal) =>
      engine.call(name, params, signal).catch(asServerFailure);
  return {
    meetings: call("meetings"),
    meeting: call("meeting"),
    meetingForCall: call("meetingForCall"),
    transcript: call("transcript"),
    deleteMeeting: call("deleteMeeting"),
    restoreMeeting: call("restoreMeeting"),
    note: call("note"),
    meetingNotes: call("meetingNotes"),
    ownerNotes: call("ownerNotes"),
    saveOwnerNotes: call("saveOwnerNotes"),
    exportNote: call("exportNote"),
    callMedia: call("callMedia"),
    importedRecording: call("importedRecording"),
    streamTicket: call("streamTicket"),
    renewStreamTicket: call("renewStreamTicket"),
    people: call("people"),
    createPerson: call("createPerson"),
    forgetVoice: call("forgetVoice"),
    meetingSpeakers: call("meetingSpeakers"),
    assignSpeaker: call("assignSpeaker"),
    markSpeakerUnknown: call("markSpeakerUnknown"),
    mergeSpeakers: call("mergeSpeakers"),
    createChat: call("createChat"),
    cancelTurn: call("cancelTurn"),
  };
}

export function mockLibraryClient(scenario: Scenario): LibraryClient {
  return { api: mockLibraryApi(scenario), sendTurn: mockSendTurn };
}
