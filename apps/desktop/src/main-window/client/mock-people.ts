// The mock engine's people and speaker handlers. They change only the people and speaker lists.
import { MockError, type MockHandlers } from "@lifefs/ui/mock";
import type { LibraryOperations } from "./api";
import type { MeetingSpeaker, Person } from "./schema";

/** The part of the mock library these handlers replace. */
interface PeopleLibrary {
  people: Person[];
  speakers: MeetingSpeaker[];
}

type PeopleOperation =
  | "people"
  | "createPerson"
  | "forgetVoice"
  | "meetingSpeakers"
  | "assignSpeaker"
  | "markSpeakerUnknown"
  | "mergeSpeakers";

// The server also forgets the voice samples taken from this call; the mock keeps no samples.
function markUnknown(library: PeopleLibrary, speaker: number): void {
  if (!library.speakers.some((entry) => entry.speaker === speaker)) {
    throw new MockError("not_found", "No such meeting or speaker.");
  }
  library.speakers = library.speakers.map((entry) =>
    entry.speaker === speaker
      ? { ...entry, identity: "marked_unknown", person_id: null, name: null }
      : entry,
  );
}

export function peopleHandlers(
  library: PeopleLibrary,
): Pick<MockHandlers<LibraryOperations>, PeopleOperation> {
  return {
    people: () => library.people,
    createPerson: ({ name }) => {
      const created = {
        id: crypto.randomUUID(),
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
    markSpeakerUnknown: ({ speaker }) => {
      markUnknown(library, speaker);
      return null;
    },
    mergeSpeakers: ({ fromSpeaker, intoSpeaker }) => {
      const movedMs =
        library.speakers.find((entry) => entry.speaker === fromSpeaker)?.spoken_ms ?? 0;
      library.speakers = library.speakers
        .filter((entry) => entry.speaker !== fromSpeaker)
        .map((entry) =>
          entry.speaker === intoSpeaker
            ? { ...entry, spoken_ms: entry.spoken_ms + movedMs }
            : entry,
        );
      return null;
    },
  };
}
