// What the main window asks the server. The HTTP client and the mock engine both implement it,
// so a screen renders the same with either.
import type {
  CallMedia,
  Chat,
  ChatEvent,
  ExportedNote,
  ImportedRecording,
  MeetingDetail,
  MeetingPage,
  MeetingSpeaker,
  Note,
  NotesView,
  OwnerNotesView,
  Person,
  StreamTarget,
  StreamTicket,
  StreamTicketRenewal,
  TranscriptPage,
} from "./schema";

/** What "remember voice" asks for when a speaker is assigned. */
export type VoiceMemory = "remember" | "skip";

export interface LibraryOperations {
  readonly meetings: {
    readonly params: { readonly page: number; readonly query: string };
    readonly output: MeetingPage;
  };
  readonly meeting: {
    readonly params: { readonly meetingId: string };
    readonly output: MeetingDetail;
  };
  /** The meeting recorded in a call folder, for a media link. */
  readonly meetingForCall: {
    readonly params: { readonly folderName: string };
    readonly output: MeetingDetail;
  };
  readonly transcript: {
    readonly params: { readonly meetingId: string; readonly afterSeq: number | null };
    readonly output: TranscriptPage;
  };
  readonly deleteMeeting: {
    readonly params: { readonly meetingId: string };
    readonly output: null;
  };
  /** Undoes a delete within its 30 days. */
  readonly restoreMeeting: {
    readonly params: { readonly meetingId: string };
    readonly output: null;
  };
  /** The rendered note file, which holds the owner's edits made before typed notes. */
  readonly note: { readonly params: { readonly meetingId: string }; readonly output: Note };
  /** The typed notes the summary step wrote, with their citations. */
  readonly meetingNotes: {
    readonly params: { readonly meetingId: string };
    readonly output: NotesView;
  };
  readonly ownerNotes: {
    readonly params: { readonly meetingId: string };
    readonly output: OwnerNotesView;
  };
  /** `expectedRevision` is the revision the draft started from, 0 when there was none. */
  readonly saveOwnerNotes: {
    readonly params: {
      readonly meetingId: string;
      readonly expectedRevision: number;
      readonly markdown: string;
    };
    readonly output: OwnerNotesView;
  };
  readonly exportNote: {
    readonly params: { readonly meetingId: string };
    readonly output: ExportedNote;
  };
  readonly callMedia: { readonly params: { readonly callId: string }; readonly output: CallMedia };
  /** The recording of a meeting imported from meeting-capture. */
  readonly importedRecording: {
    readonly params: { readonly meetingId: string };
    readonly output: ImportedRecording;
  };
  /** Leave to stream one recording file that only Drive keeps. */
  readonly streamTicket: { readonly params: StreamTarget; readonly output: StreamTicket };
  readonly renewStreamTicket: {
    readonly params: StreamTarget & { readonly ticket: string };
    readonly output: StreamTicketRenewal;
  };
  readonly people: { readonly params: null; readonly output: Person[] };
  readonly createPerson: { readonly params: { readonly name: string }; readonly output: Person };
  readonly forgetVoice: { readonly params: { readonly personId: string }; readonly output: null };
  readonly meetingSpeakers: {
    readonly params: { readonly meetingId: string };
    readonly output: MeetingSpeaker[];
  };
  readonly assignSpeaker: {
    readonly params: {
      readonly meetingId: string;
      readonly speaker: number;
      readonly personId: string;
      readonly voice: VoiceMemory;
      readonly namingLine: string | null;
    };
    readonly output: null;
  };
  readonly mergeSpeakers: {
    readonly params: {
      readonly meetingId: string;
      readonly fromSpeaker: number;
      readonly intoSpeaker: number;
    };
    readonly output: null;
  };
  /** The owner says the speaker is nobody to name; a voice stored from them is forgotten. */
  readonly markSpeakerUnknown: {
    readonly params: { readonly meetingId: string; readonly speaker: number };
    readonly output: null;
  };
  readonly createChat: { readonly params: null; readonly output: Chat };
  /** `ended`: the turn had finished before the stop arrived (409), so nothing runs. */
  readonly cancelTurn: {
    readonly params: { readonly chatId: string };
    readonly output: "stopping" | "ended";
  };
}

type LibraryOperationName = keyof LibraryOperations;

/** One function per operation. A failure rejects with `ServerFailure` from `server/api`. */
export type LibraryApi = {
  readonly [K in LibraryOperationName]: (
    params: LibraryOperations[K]["params"],
    signal?: AbortSignal,
  ) => Promise<LibraryOperations[K]["output"]>;
};

/**
 * Sends one chat turn and reports each event as it arrives. Resolves when the stream closes,
 * normally after `message_end` or `error`. An aborted signal ends it without a further event.
 */
export type SendTurn = (
  turn: { readonly chatId: string; readonly text: string },
  onEvent: (event: ChatEvent) => void,
  signal: AbortSignal,
) => Promise<void>;

export interface LibraryClient {
  readonly api: LibraryApi;
  readonly sendTurn: SendTurn;
}
