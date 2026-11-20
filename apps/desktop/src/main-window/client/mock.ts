// The library over the mock engine, for `?scenario=` and for screens whose routes are not on the
// server yet.
import {
  createMockEngine,
  type DataScenario,
  MockError,
  type MockHandlers,
  type Scenario,
} from "@lifefs/ui/mock";
import type { LibraryApi, LibraryClient, LibraryOperations, SendTurn } from "./api";
import {
  mockCallMedia,
  mockMeetings,
  mockPeople,
  mockSpeakers,
  mockTranscript,
} from "./mock-world";
import type { MeetingDetail, MeetingSpeaker, Person, TranscriptLine } from "./schema";

const PAGE_MEETINGS = 4;
const PAGE_LINES = 50;

/** The library one mock engine holds. Handlers replace its lists; the transcript never changes. */
interface MockLibrary {
  meetings: MeetingDetail[];
  people: Person[];
  speakers: MeetingSpeaker[];
  readonly transcript: readonly TranscriptLine[];
}

type MeetingOperation =
  | "meetings"
  | "meeting"
  | "meetingForCall"
  | "transcript"
  | "deleteMeeting"
  | "note"
  | "editNote"
  | "exportNote"
  | "callMedia";

function meetingHandlers(
  library: MockLibrary,
): Pick<MockHandlers<LibraryOperations>, MeetingOperation> {
  const { transcript } = library;
  const found = (matches: (meeting: MeetingDetail) => boolean): MeetingDetail => {
    const meeting = library.meetings.find(matches);
    if (meeting === undefined) throw new MockError("not_found", "No such meeting.");
    return meeting;
  };
  return {
    meetings: ({ page, query }) => {
      const matching = library.meetings.filter((meeting) =>
        meeting.title.toLowerCase().includes(query.toLowerCase()),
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
      library.meetings = library.meetings.filter((meeting) => meeting.id !== meetingId);
      return null;
    },
    note: ({ meetingId }) => {
      const { note } = found((meeting) => meeting.id === meetingId);
      if (note === null) throw new MockError("not_found", "This meeting has no note yet.");
      return note;
    },
    editNote: ({ meetingId, expectedRevision, newText }) => {
      const meeting = found((candidate) => candidate.id === meetingId);
      if (meeting.note?.revision !== expectedRevision) {
        throw new MockError("conflict", "The note changed since you opened it. Read it again.");
      }
      const saved = { revision: expectedRevision + 1, markdown: newText };
      library.meetings = library.meetings.map((candidate) =>
        candidate.id === meetingId ? { ...candidate, note: saved } : candidate,
      );
      return saved;
    },
    exportNote: ({ meetingId }) => ({
      path: `/Users/you/Documents/lifefs/Meetings/2026/11/${meetingId}.md`,
    }),
    callMedia: ({ callId }) => mockCallMedia(found((meeting) => meeting.call_id === callId).media),
  };
}

type PeopleOperation =
  | "people"
  | "createPerson"
  | "forgetVoice"
  | "meetingSpeakers"
  | "assignSpeaker"
  | "mergeSpeakers";

function peopleHandlers(
  library: MockLibrary,
): Pick<MockHandlers<LibraryOperations>, PeopleOperation> {
  return {
    people: () => library.people,
    createPerson: ({ name }) => {
      const created = {
        id: `person-${String(library.people.length + 1)}`,
        name,
        voice: "none" as const,
        meeting_count: 0,
      };
      library.people = [...library.people, created];
      return created;
    },
    forgetVoice: ({ personId }) => {
      library.people = library.people.map((person) =>
        person.id === personId ? { ...person, voice: "none" as const } : person,
      );
      return null;
    },
    meetingSpeakers: () => library.speakers,
    assignSpeaker: ({ speaker, personId, voice }) => {
      const assigned = library.people.find((person) => person.id === personId);
      library.speakers = library.speakers.map((entry) =>
        entry.speaker === speaker
          ? { ...entry, identity: "confirmed", person_id: personId, name: assigned?.name ?? null }
          : entry,
      );
      if (voice === "remember") {
        library.people = library.people.map((person) =>
          person.id === personId ? { ...person, voice: "enrolled" as const } : person,
        );
      }
      return null;
    },
    mergeSpeakers: ({ fromSpeaker }) => {
      library.speakers = library.speakers.filter((entry) => entry.speaker !== fromSpeaker);
      return null;
    },
  };
}

function handlers(scenario: DataScenario): MockHandlers<LibraryOperations> {
  const isPopulated = scenario === "populated";
  const library: MockLibrary = {
    meetings: isPopulated ? mockMeetings() : [],
    people: isPopulated ? mockPeople() : [],
    speakers: isPopulated ? mockSpeakers() : [],
    transcript: isPopulated ? mockTranscript() : [],
  };
  return {
    ...meetingHandlers(library),
    ...peopleHandlers(library),
    createChat: () => ({ id: "chat-mock" }),
    cancelTurn: () => null,
  };
}

const MOCK_ANSWER = [
  "The release moved to Thursday ",
  "[meeting:weekly-sync:seq:2]. ",
  "Arjun took the vendor quote ",
  "[meeting:weekly-sync:seq:3].",
];
const MOCK_DELTA_MS = 180;

/** Streams a fixed answer with two citations, slowly enough to show the running state. */
const mockSendTurn: SendTurn = async (_turn, onEvent, signal) => {
  const wait = () =>
    new Promise<void>((resolve) => {
      setTimeout(resolve, MOCK_DELTA_MS);
    });
  onEvent({ event: "tool_start", tool: "search_meetings" });
  await wait();
  onEvent({ event: "tool_end", tool: "search_meetings" });
  for (const text of MOCK_ANSWER) {
    if (signal.aborted) return;
    onEvent({ event: "delta", text });
    await wait();
  }
  if (!signal.aborted) onEvent({ event: "message_end" });
};

function mockLibraryApi(scenario: Scenario): LibraryApi {
  const engine = createMockEngine<LibraryOperations>({ scenario, handlers, latencyMs: 120 });
  return {
    meetings: (params, signal) => engine.call("meetings", params, signal),
    meeting: (params, signal) => engine.call("meeting", params, signal),
    meetingForCall: (params, signal) => engine.call("meetingForCall", params, signal),
    transcript: (params, signal) => engine.call("transcript", params, signal),
    deleteMeeting: (params, signal) => engine.call("deleteMeeting", params, signal),
    note: (params, signal) => engine.call("note", params, signal),
    editNote: (params, signal) => engine.call("editNote", params, signal),
    exportNote: (params, signal) => engine.call("exportNote", params, signal),
    callMedia: (params, signal) => engine.call("callMedia", params, signal),
    people: (params, signal) => engine.call("people", params, signal),
    createPerson: (params, signal) => engine.call("createPerson", params, signal),
    forgetVoice: (params, signal) => engine.call("forgetVoice", params, signal),
    meetingSpeakers: (params, signal) => engine.call("meetingSpeakers", params, signal),
    assignSpeaker: (params, signal) => engine.call("assignSpeaker", params, signal),
    mergeSpeakers: (params, signal) => engine.call("mergeSpeakers", params, signal),
    createChat: (params, signal) => engine.call("createChat", params, signal),
    cancelTurn: (params, signal) => engine.call("cancelTurn", params, signal),
  };
}

export function mockLibraryClient(scenario: Scenario): LibraryClient {
  return { api: mockLibraryApi(scenario), sendTurn: mockSendTurn };
}
