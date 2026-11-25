// The meeting's typed notes and the owner's own notes, through TanStack Query.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { LibraryOperations } from "./api";
import { libraryKeys, useLibraryClient } from "./queries";
import type { NotesState } from "./schema";

/** How often notes still waiting on the summary step are read again. */
const PENDING_NOTES_REFETCH_MS = 10_000;

export function useMeetingNotes(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.notes(meetingId),
    queryFn: ({ signal }) => api.meetingNotes({ meetingId }, signal),
    // The main window hears no job-finished signal, so pending notes poll until they change.
    refetchInterval: (query) => {
      const state = query.state.data?.state;
      return state !== undefined && isAwaitingRun(state) ? PENDING_NOTES_REFETCH_MS : false;
    },
  });
}

/** Whether the server expects an extraction run that would change the notes. */
function isAwaitingRun(state: NotesState): boolean {
  switch (state.kind) {
    case "pending":
      return true;
    // The server says no run will come until the call or the settings change.
    case "will_not_extract":
    case "ready":
    case "outdated":
    case "empty":
    case "partial":
      return false;
  }
}

export function useOwnerNotes(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.ownerNotes(meetingId),
    queryFn: ({ signal }) => api.ownerNotes({ meetingId }, signal),
  });
}

type OwnerNotesSave = Omit<LibraryOperations["saveOwnerNotes"]["params"], "meetingId">;

export function useSaveOwnerNotes(meetingId: string) {
  const { api } = useLibraryClient();
  const client = useQueryClient();
  const queryKey = libraryKeys.ownerNotes(meetingId);
  return useMutation({
    mutationFn: (save: OwnerNotesSave) => api.saveOwnerNotes({ meetingId, ...save }),
    onSuccess: (saved) => {
      client.setQueryData(queryKey, saved);
    },
    // A refused save means the notes moved on: read them again.
    onError: () => client.invalidateQueries({ queryKey }),
  });
}
