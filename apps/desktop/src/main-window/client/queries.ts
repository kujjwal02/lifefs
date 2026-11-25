// Server state for the main window's screens, through TanStack Query. A screen never copies a
// reply into local state. `asyncState` and `failureMessage` come from `server/queries` and
// `server/api`.
import {
  keepPreviousData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { createContext, useContext, useEffect, useMemo } from "react";
import { failureMessage, ServerFailure } from "../../server/api";
import type { LibraryApi, LibraryClient, LibraryOperations, VoiceMemory } from "./api";
import type { DeletedMeeting, MeetingSpeaker, TranscriptLine } from "./schema";

/** A record the server does not have reads as `null`, so its screen shows the empty state. */
async function absentWhenNotFound<Found>(reading: Promise<Found>): Promise<Found | null> {
  try {
    return await reading;
  } catch (failure) {
    if (failure instanceof ServerFailure && failure.kind === "not_found") return null;
    throw failure;
  }
}

/** The transcript's first page has no line before it. */
function firstPageAfterSeq(): number | null {
  return null;
}

export const LibraryClientContext = createContext<LibraryClient | null>(null);

function useLibraryClient(): LibraryClient {
  const client = useContext(LibraryClientContext);
  if (client === null) throw new Error("LibraryClientContext: render inside the main window");
  return client;
}

/** A stream ticket renews on its own clock and is never cached, so it skips TanStack Query. */
export function useStreamTicketApi(): Pick<LibraryApi, "streamTicket" | "renewStreamTicket"> {
  return useLibraryClient().api;
}

const libraryKeys = {
  meetings: (query: string) => ["meetings", "list", query] as const,
  allMeetings: ["meetings"] as const,
  meetingLists: ["meetings", "list"] as const,
  callLookups: ["meetings", "call"] as const,
  meeting: (meetingId: string) => ["meetings", "detail", meetingId] as const,
  meetingForCall: (folderName: string) => ["meetings", "call", folderName] as const,
  transcript: (meetingId: string) => ["meetings", "transcript", meetingId] as const,
  note: (meetingId: string) => ["meetings", "note", meetingId] as const,
  speakers: (meetingId: string) => ["meetings", "speakers", meetingId] as const,
  callMedia: (callId: string) => ["calls", "media", callId] as const,
  importedRecording: (meetingId: string) => ["meetings", "imported-recording", meetingId] as const,
  people: ["people"] as const,
};

/** Meetings, newest first, one page at a time. `query` is the search box text. */
export function useMeetings(query: string) {
  const { api } = useLibraryClient();
  return useInfiniteQuery({
    queryKey: libraryKeys.meetings(query),
    queryFn: ({ pageParam, signal }) => api.meetings({ page: pageParam, query }, signal),
    initialPageParam: 1,
    getNextPageParam: (last) => last.next_page,
    placeholderData: keepPreviousData,
  });
}

export function useMeeting(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.meeting(meetingId),
    queryFn: ({ signal }) => absentWhenNotFound(api.meeting({ meetingId }, signal)),
  });
}

export function useMeetingForCall(folderName: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.meetingForCall(folderName),
    queryFn: ({ signal }) => absentWhenNotFound(api.meetingForCall({ folderName }, signal)),
  });
}

/** A meeting's transcript as the screens read it: every page, fetched in order. */
export type WholeTranscript =
  | { readonly status: "loading" }
  | { readonly status: "failed"; readonly message: string; readonly retry: () => void }
  /** Some pages are in; the rest are on the way. */
  | { readonly status: "reading"; readonly lines: readonly TranscriptLine[] }
  | { readonly status: "complete"; readonly lines: readonly TranscriptLine[] };

/**
 * Every transcript page of a meeting. The synced scroll and a citation's line need the whole
 * transcript, so the next page is asked for as soon as one lands.
 */
export function useWholeTranscript(meetingId: string): WholeTranscript {
  const { api } = useLibraryClient();
  const transcript = useInfiniteQuery({
    queryKey: libraryKeys.transcript(meetingId),
    queryFn: ({ pageParam, signal }) => api.transcript({ meetingId, afterSeq: pageParam }, signal),
    initialPageParam: firstPageAfterSeq(),
    getNextPageParam: (last) => last.next_after_seq,
  });
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = transcript;
  useEffect(() => {
    if (hasNextPage && !isFetchingNextPage) void fetchNextPage();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);
  const lines = useMemo(
    () => transcript.data?.pages.flatMap((page) => page.lines) ?? [],
    [transcript.data],
  );
  switch (transcript.status) {
    case "pending":
      return { status: "loading" };
    case "error":
      return {
        status: "failed",
        message: failureMessage(transcript.error),
        retry: () => void transcript.refetch(),
      };
    case "success":
      return hasNextPage ? { status: "reading", lines } : { status: "complete", lines };
  }
}

export function useNote(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.note(meetingId),
    queryFn: ({ signal }) => absentWhenNotFound(api.note({ meetingId }, signal)),
  });
}

export function useMeetingSpeakers(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.speakers(meetingId),
    queryFn: ({ signal }) => api.meetingSpeakers({ meetingId }, signal),
  });
}

/** The media of a call. Pass `null` for a meeting with no call: the query then stays idle. */
export function useCallMedia(callId: string | null) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.callMedia(callId ?? ""),
    queryFn: ({ signal }) => absentWhenNotFound(api.callMedia({ callId: callId ?? "" }, signal)),
    enabled: callId !== null,
  });
}

/**
 * The recording of a meeting imported from meeting-capture. Pass `null` for any other meeting:
 * the query then stays idle.
 */
export function useImportedRecording(meetingId: string | null) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.importedRecording(meetingId ?? ""),
    queryFn: ({ signal }) =>
      absentWhenNotFound(api.importedRecording({ meetingId: meetingId ?? "" }, signal)),
    enabled: meetingId !== null,
  });
}

export function usePeople() {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.people,
    queryFn: ({ signal }) => api.people(null, signal),
  });
}

export function useEditNote(meetingId: string) {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (edit: Omit<LibraryOperations["editNote"]["params"], "meetingId">) =>
      api.editNote({ meetingId, ...edit }),
    onSuccess: (saved) => {
      client.setQueryData(libraryKeys.note(meetingId), saved);
    },
    // A refused edit means the note moved on: read it again.
    onError: () => client.invalidateQueries({ queryKey: libraryKeys.note(meetingId) }),
  });
}

export function useExportNote() {
  const { api } = useLibraryClient();
  return useMutation({ mutationFn: (meetingId: string) => api.exportNote({ meetingId }) });
}

/**
 * The variables name the meeting, so the undo offer can say which one went. `onDeleted` sits on
 * the mutation, not on `mutate`, so it runs even when the deleting page has unmounted.
 */
export function useDeleteMeeting(onDeleted: (meeting: DeletedMeeting) => void) {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (meeting: DeletedMeeting) => api.deleteMeeting({ meetingId: meeting.id }),
    onSuccess: (_reply, meeting) => {
      // Rereading the deleted meeting's own records would only find it gone, so they are
      // dropped. A call page's lookup does not name the meeting, so every lookup goes.
      for (const queryKey of [
        libraryKeys.meeting(meeting.id),
        libraryKeys.transcript(meeting.id),
        libraryKeys.note(meeting.id),
        libraryKeys.speakers(meeting.id),
        libraryKeys.callLookups,
      ]) {
        client.removeQueries({ queryKey });
      }
      onDeleted(meeting);
      return client.invalidateQueries({ queryKey: libraryKeys.meetingLists });
    },
  });
}

export function useRestoreMeeting() {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (meetingId: string) => api.restoreMeeting({ meetingId }),
    onSuccess: () => client.invalidateQueries({ queryKey: libraryKeys.allMeetings }),
  });
}

/**
 * Speaker names show in the transcript, so a change rereads both. A refused change rereads too:
 * a 409 on an assign means the speaker numbers changed, and the list must show the new ones.
 */
function useSpeakerChange<Change>(meetingId: string, change: (input: Change) => Promise<null>) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: change,
    onSettled: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: libraryKeys.speakers(meetingId) }),
        client.invalidateQueries({ queryKey: libraryKeys.transcript(meetingId) }),
        client.invalidateQueries({ queryKey: libraryKeys.people }),
      ]),
  });
}

/** Sends the naming line of the speaker's list, so the server refuses a renumbered call. */
export function useAssignSpeaker(meetingId: string) {
  const { api } = useLibraryClient();
  return useSpeakerChange(
    meetingId,
    ({ speaker, ...choice }: { speaker: MeetingSpeaker; personId: string; voice: VoiceMemory }) =>
      api.assignSpeaker({
        meetingId,
        speaker: speaker.speaker,
        namingLine: speaker.naming_line,
        ...choice,
      }),
  );
}

export function useMarkSpeakerUnknown(meetingId: string) {
  const { api } = useLibraryClient();
  return useSpeakerChange(meetingId, (speaker: number) =>
    api.markSpeakerUnknown({ meetingId, speaker }),
  );
}

export function useMergeSpeakers(meetingId: string) {
  const { api } = useLibraryClient();
  return useSpeakerChange(
    meetingId,
    (merge: Omit<LibraryOperations["mergeSpeakers"]["params"], "meetingId">) =>
      api.mergeSpeakers({ meetingId, ...merge }),
  );
}

export function useCreatePerson() {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => api.createPerson({ name }),
    onSuccess: () => client.invalidateQueries({ queryKey: libraryKeys.people }),
  });
}

export function useForgetVoice() {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (personId: string) => api.forgetVoice({ personId }),
    onSuccess: () => client.invalidateQueries({ queryKey: libraryKeys.people }),
  });
}
