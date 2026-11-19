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
import { createContext, useContext } from "react";
import type { LibraryClient, LibraryOperations } from "./api";

export const LibraryClientContext = createContext<LibraryClient | null>(null);

export function useLibraryClient(): LibraryClient {
  const client = useContext(LibraryClientContext);
  if (client === null) throw new Error("LibraryClientContext: render inside the main window");
  return client;
}

export const libraryKeys = {
  meetings: (query: string) => ["meetings", "list", query] as const,
  allMeetings: ["meetings"] as const,
  meeting: (meetingId: string) => ["meetings", "detail", meetingId] as const,
  meetingForCall: (folderName: string) => ["meetings", "call", folderName] as const,
  transcript: (meetingId: string) => ["meetings", "transcript", meetingId] as const,
  note: (meetingId: string) => ["meetings", "note", meetingId] as const,
  speakers: (meetingId: string) => ["meetings", "speakers", meetingId] as const,
  callMedia: (callId: string) => ["calls", "media", callId] as const,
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
    queryFn: ({ signal }) => api.meeting({ meetingId }, signal),
  });
}

export function useMeetingForCall(folderName: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.meetingForCall(folderName),
    queryFn: ({ signal }) => api.meetingForCall({ folderName }, signal),
  });
}

/** Every transcript page of a meeting, fetched in order. */
export function useTranscript(meetingId: string) {
  const { api } = useLibraryClient();
  return useInfiniteQuery({
    queryKey: libraryKeys.transcript(meetingId),
    queryFn: ({ pageParam, signal }) => api.transcript({ meetingId, afterSeq: pageParam }, signal),
    initialPageParam: null as number | null,
    getNextPageParam: (last) => last.next_after_seq,
  });
}

export function useNote(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.note(meetingId),
    queryFn: ({ signal }) => api.note({ meetingId }, signal),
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
    queryFn: ({ signal }) => api.callMedia({ callId: callId ?? "" }, signal),
    enabled: callId !== null,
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

export function useDeleteMeeting() {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (meetingId: string) => api.deleteMeeting({ meetingId }),
    onSuccess: () => client.invalidateQueries({ queryKey: libraryKeys.allMeetings }),
  });
}

/** Speaker names show in the transcript, so a change rereads both. */
function useSpeakerChange<Change>(meetingId: string, change: (input: Change) => Promise<null>) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: change,
    onSuccess: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: libraryKeys.speakers(meetingId) }),
        client.invalidateQueries({ queryKey: libraryKeys.transcript(meetingId) }),
        client.invalidateQueries({ queryKey: libraryKeys.people }),
      ]),
  });
}

export function useAssignSpeaker(meetingId: string) {
  const { api } = useLibraryClient();
  return useSpeakerChange(
    meetingId,
    (assignment: Omit<LibraryOperations["assignSpeaker"]["params"], "meetingId">) =>
      api.assignSpeaker({ meetingId, ...assignment }),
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
