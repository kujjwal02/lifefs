// Server state for the views, through TanStack Query. Views never copy a reply into local state.
import type { AsyncState } from "@lifefs/ui";
import {
  type QueryClient,
  type UseQueryResult,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { createContext, useContext } from "react";
import { commands } from "../gen/bindings";
import { failureMessage, type ServerApi } from "./api";
import type { LiveCall, SourceKind } from "./schema";
import { relayStop } from "./stop-relay";

export const ServerApiContext = createContext<ServerApi | null>(null);

export function useServerApi(): ServerApi {
  const api = useContext(ServerApiContext);
  if (api === null) throw new Error("ServerApiContext: wrap the window in its provider");
  return api;
}

/** How often an open window rereads the server. The menu bar icon polls on its own. */
const REFRESH_MS = 5_000;
export const RECENT_NOTE_LIMIT = 5;

const keys = {
  liveCalls: ["calls", "live"],
  recentNotes: ["notes", "recent"],
  sourcesHealth: ["sources", "health"],
  notesSettings: ["settings", "notes"],
  agentHealth: ["agents", "health"],
} as const;

export function useLiveCalls() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.liveCalls,
    queryFn: ({ signal }) => api.liveCalls(null, signal),
    refetchInterval: REFRESH_MS,
  });
}

export function useRecentNotes() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.recentNotes,
    queryFn: ({ signal }) => api.recentNotes({ limit: RECENT_NOTE_LIMIT }, signal),
    refetchInterval: REFRESH_MS,
  });
}

export function useSourcesHealth() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.sourcesHealth,
    queryFn: ({ signal }) => api.sourcesHealth(null, signal),
    refetchInterval: REFRESH_MS,
  });
}

export function useNotesSettings() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.notesSettings,
    queryFn: ({ signal }) => api.notesSettings(null, signal),
  });
}

const CHECKING_POLL_MS = 3_000;

export function useAgentHealth() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.agentHealth,
    queryFn: ({ signal }) => api.agentHealth(null, signal),
    // The server checks in the background; ask again until its first result lands.
    refetchInterval: (query) =>
      query.state.data?.status === "checking" ? CHECKING_POLL_MS : false,
  });
}

function refresh(client: QueryClient, key: readonly string[]): Promise<void> {
  return client.invalidateQueries({ queryKey: key });
}

export function useStopCall() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (call: LiveCall) => {
      await api.stopCall({ callId: call.id });
      await relayStop(call);
    },
    onSettled: () =>
      Promise.all([refresh(client, keys.liveCalls), refresh(client, keys.recentNotes)]),
  });
}

export function useSetSourcePaused() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    // In the app the switch goes through its own pause log first, so the Meet tab and the huddle
    // reader stop before the server hears, and a pause holds with the server down.
    mutationFn: (change: { readonly source: SourceKind; readonly isPaused: boolean }) =>
      isTauri()
        ? commands.setSourceSwitch(change.source, change.isPaused)
        : api.setSourcePaused(change),
    onSettled: () => refresh(client, keys.sourcesHealth),
  });
}

export function useRetryJob() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (jobId: string) => api.retryJob({ jobId }),
    // The inspector's job and event queries start with "jobs".
    onSettled: () => Promise.all([refresh(client, keys.recentNotes), refresh(client, ["jobs"])]),
  });
}

export function useSetNotesFolder() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (folder: string) => api.setNotesFolder({ folder }),
    onSuccess: (saved) => {
      client.setQueryData(keys.notesSettings, saved);
    },
  });
}

/** Maps a query onto the four states `AsyncView` renders. */
export function asyncState<T>(
  query: UseQueryResult<T>,
  isEmpty: (value: T) => boolean,
): AsyncState<T> {
  switch (query.status) {
    case "pending":
      return { status: "loading" };
    case "error":
      return {
        status: "error",
        message: failureMessage(query.error),
        retry: () => void query.refetch(),
      };
    case "success":
      return isEmpty(query.data) ? { status: "empty" } : { status: "ready", value: query.data };
  }
}
