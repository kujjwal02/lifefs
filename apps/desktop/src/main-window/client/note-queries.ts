// The meeting's typed notes and the owner's own notes, through TanStack Query.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { LibraryOperations } from "./api";
import { libraryKeys, useLibraryClient } from "./queries";

export function useMeetingNotes(meetingId: string) {
  const { api } = useLibraryClient();
  return useQuery({
    queryKey: libraryKeys.notes(meetingId),
    queryFn: ({ signal }) => api.meetingNotes({ meetingId }, signal),
  });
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
