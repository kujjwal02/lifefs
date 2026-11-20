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
import { commands, type DeviceSource } from "../gen/bindings";
import { failureMessage, type ServerApi } from "./api";
import type { SourceHealth, SourceKind } from "./schema";

export const ServerApiContext = createContext<ServerApi | null>(null);

export function useServerApi(): ServerApi {
  const api = useContext(ServerApiContext);
  if (api === null) throw new Error("ServerApiContext: wrap the window in its provider");
  return api;
}

/** How often an open window rereads the server. The menu bar icon polls on its own. */
const REFRESH_MS = 5_000;

const keys = {
  liveCalls: ["calls", "live"],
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

/** The sources whose calls start on this Mac. The app owns their pause; the server never holds it. */
const DEVICE_SOURCES = {
  meet: true,
  "slack-huddle": true,
  "google-calendar": false,
  "mc-legacy": false,
  "call-audio": false,
} as const satisfies Record<SourceKind, boolean>;

export function isDeviceSource(source: SourceKind): source is DeviceSource {
  return DEVICE_SOURCES[source];
}

/** The server's source rows, with the pauses this Mac holds for Meet and Slack huddles. */
async function sourcesWithDevicePauses(
  api: ServerApi,
  signal: AbortSignal,
): Promise<SourceHealth[]> {
  const [listed, pausedHere] = await Promise.all([
    api.sourcesHealth(null, signal),
    commands.pausedDeviceSources(),
  ]);
  const paused = new Set<SourceKind>(pausedHere);
  return listed.map((health) =>
    isDeviceSource(health.source) && paused.has(health.source)
      ? { ...health, connection: "paused" }
      : health,
  );
}

export function useSourcesHealth() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.sourcesHealth,
    queryFn: ({ signal }) =>
      isTauri() ? sourcesWithDevicePauses(api, signal) : api.sourcesHealth(null, signal),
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

export function useSetSourcePaused() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    // The app owns the pause of Meet and Slack huddles: it stops new calls on this Mac, and a
    // call already recording goes on. The server owns the pause of cloud sources.
    mutationFn: (change: { readonly source: SourceKind; readonly isPaused: boolean }) =>
      isTauri() && isDeviceSource(change.source)
        ? commands.setDevicePause(change.source, change.isPaused)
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
    onSettled: () => refresh(client, ["jobs"]),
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
