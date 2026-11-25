// The mock engine's typed notes and the owner's own notes. Every citation names a line of
// `mockTranscript`: its `seq`, its `start_ms` (seq × 6 s) and words that line says.
import { MockError, type MockHandlers } from "@lifefs/ui/mock";
import type { LibraryOperations } from "./api";
import { mockMeetingIds } from "./mock-world";
import type { CiteView, NotesBody, NotesState, OwnerNotesState, OwnerNotesView } from "./schema";

const MAX_OWNER_NOTES_CHARS = 100_000;

function hoursAgo(hours: number): string {
  return new Date(Date.now() - hours * 3_600_000).toISOString();
}

function cite(seq: number, quote: string, verdict: CiteView["verdict"] = "exact"): CiteView {
  return { seq, start_ms: seq * 6_000, quote, verdict };
}

const weeklySyncNotes: NotesBody = {
  summary:
    "The release waits on the review, which moves to Thursday. Arjun takes the vendor quote " +
    "first, and the migration still needs a dry run of its backfill.",
  my_commitments: [
    {
      task: "Confirm the release date with the team",
      recipient: "Priya",
      due: "Thursday",
      strength: "committed",
      cites: [cite(0, "start with the release date")],
    },
    {
      task: "Look over the build before the review",
      recipient: "Arjun",
      due: null,
      strength: "hedged",
      cites: [cite(7, "the build is ready", "fuzzy")],
    },
    {
      task: "Write up the migration plan",
      recipient: null,
      due: null,
      strength: "aspirational",
      cites: [cite(11, "the backfill needs a dry run", "neighbour")],
    },
  ],
  action_items: [
    {
      task: "Get the vendor quote",
      owner: "Arjun",
      due: "before Thursday",
      cites: [cite(3, "take the vendor quote")],
    },
    {
      task: "Send the revised release plan",
      owner: "Priya",
      due: "Friday",
      cites: [
        cite(1, "the review is what holds it"),
        cite(12, "start with the release date", "neighbour"),
      ],
    },
    {
      task: "Move the review on the calendar",
      owner: "arjun",
      due: null,
      cites: [cite(14, "move the review to Thursday", "moved")],
    },
    {
      task: "Book a migration review",
      owner: "Meera",
      due: null,
      cites: [cite(16, "What is left on the migration")],
    },
    {
      task: "Dry-run the backfill",
      owner: null,
      due: null,
      cites: [cite(5, "the backfill needs a dry run")],
    },
  ],
  decisions: [{ decision: "The review moves to Thursday", cites: [cite(2, "move the review")] }],
  open_questions: [
    {
      question: "What is left on the migration beyond the two tables?",
      cites: [cite(4, "What is left on the migration?")],
    },
  ],
  caption_fixes: [
    { heard: "back fill", likely: "backfill", is_unsure: false, cites: [cite(5, "backfill")] },
    {
      heard: "Thursday",
      likely: "Tuesday",
      is_unsure: true,
      cites: [cite(8, "the review to Thursday")],
    },
  ],
};

const roadmapNotes: NotesBody = {
  summary: "The roadmap keeps the release first. Nothing else moved.",
  my_commitments: [],
  action_items: [],
  decisions: [{ decision: "The release stays first", cites: [cite(0, "the release date")] }],
  open_questions: [],
  caption_fixes: [],
};

/** Notes of an older transcript: the server leaves their citations out. */
const designReviewNotes: NotesBody = {
  summary: "The team walked the new onboarding screens and agreed to cut the second step.",
  my_commitments: [
    {
      task: "Share the revised flow",
      recipient: "Kabir",
      due: "Monday",
      strength: "committed",
      cites: [],
    },
  ],
  action_items: [{ task: "Redraw the empty state", owner: "Meera", due: null, cites: [] }],
  decisions: [{ decision: "Cut the second onboarding step", cites: [] }],
  open_questions: [{ question: "Who writes the empty-state copy?", cites: [] }],
  caption_fixes: [],
};

/** Every `NotesState` kind, spread across the mock meetings. */
function mockNotesStates(): ReadonlyMap<string, NotesState> {
  const ids = mockMeetingIds;
  return new Map<string, NotesState>([
    [
      ids.weeklySync,
      {
        kind: "ready",
        made_at: hoursAgo(1),
        notes: weeklySyncNotes,
        quotes: { exact: 9, neighbour: 2, fuzzy: 1, moved: 1, failed: 1, dropped_item_count: 0 },
      },
    ],
    [ids.vendorRenewal, { kind: "pending" }],
    [ids.oneOnOne, { kind: "empty", made_at: hoursAgo(25) }],
    [ids.designReview, { kind: "outdated", made_at: hoursAgo(50), notes: designReviewNotes }],
    [ids.hiringDebrief, { kind: "partial", made_at: hoursAgo(72), failure: "rate_limit" }],
    [ids.standup, { kind: "pending" }],
    [
      ids.roadmap,
      {
        kind: "ready",
        made_at: hoursAgo(480),
        notes: roadmapNotes,
        quotes: { exact: 1, neighbour: 0, fuzzy: 0, moved: 0, failed: 0, dropped_item_count: 0 },
      },
    ],
    [ids.planning, { kind: "partial", made_at: hoursAgo(720), failure: "not_installed" }],
  ]);
}

/** The owner's notes each mock meeting starts with; a meeting not named here is blank. */
export function mockOwnerNotes(): Map<string, OwnerNotesState> {
  return new Map<string, OwnerNotesState>([
    [
      mockMeetingIds.weeklySync,
      {
        kind: "written",
        revision: 2,
        markdown: "Ask Arjun whether the quote covers **support**.\n\n- Check the dry-run date\n",
        written_at: hoursAgo(1),
      },
    ],
  ]);
}

/** Meetings whose rendered note the owner edited before typed notes. */
const earlierEditCounts = new Map<string, number>([
  [mockMeetingIds.weeklySync, 2],
  [mockMeetingIds.designReview, 1],
]);

/** The part of the mock library these handlers read and replace. */
interface NotesLibrary {
  readonly meetings: readonly { readonly id: string }[];
  ownerNotes: Map<string, OwnerNotesState>;
}

type NotesOperation = "meetingNotes" | "ownerNotes" | "saveOwnerNotes";

function ownerNotesView(library: NotesLibrary, meetingId: string): OwnerNotesView {
  return {
    meeting_id: meetingId,
    notes: library.ownerNotes.get(meetingId) ?? { kind: "blank" },
    earlier_note_edit_count: earlierEditCounts.get(meetingId) ?? 0,
  };
}

function revisionOf(notes: OwnerNotesState): number {
  switch (notes.kind) {
    case "blank":
      return 0;
    case "written":
      return notes.revision;
  }
}

export function notesHandlers(
  library: NotesLibrary,
): Pick<MockHandlers<LibraryOperations>, NotesOperation> {
  const states = mockNotesStates();
  const known = (meetingId: string): void => {
    if (!library.meetings.some((meeting) => meeting.id === meetingId)) {
      throw new MockError("not_found", "No such meeting.");
    }
  };
  return {
    meetingNotes: ({ meetingId }) => {
      known(meetingId);
      return { meeting_id: meetingId, state: states.get(meetingId) ?? { kind: "pending" } };
    },
    ownerNotes: ({ meetingId }) => {
      known(meetingId);
      return ownerNotesView(library, meetingId);
    },
    saveOwnerNotes: ({ meetingId, expectedRevision, markdown }) => {
      known(meetingId);
      const current = ownerNotesView(library, meetingId).notes;
      const revision = revisionOf(current);
      if (revision !== expectedRevision) {
        const words = `Your notes are at revision ${String(revision)}.`;
        throw new MockError("conflict", `${words} Read them again, then save.`);
      }
      if (markdown.length > MAX_OWNER_NOTES_CHARS) {
        throw new MockError("invalid", "Your notes are too long to save.");
      }
      if (current.kind === "written" && current.markdown === markdown) {
        throw new MockError("invalid", "Your notes have not changed.");
      }
      const saved: OwnerNotesState = {
        kind: "written",
        revision: revision + 1,
        markdown,
        written_at: new Date().toISOString(),
      };
      library.ownerNotes = new Map(library.ownerNotes).set(meetingId, saved);
      return ownerNotesView(library, meetingId);
    },
  };
}
