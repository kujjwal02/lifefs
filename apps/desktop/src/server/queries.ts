// Server state for the views, through TanStack Query. Views never copy a reply into local state.
import type { AsyncState, FilledAsyncState } from "@lifefs/ui";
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

export const keys = {
  liveCalls: ["calls", "live"],
  sourcesHealth: ["sources", "health"],
  notesSettings: ["settings", "notes"],
  agentHealth: ["agents", "health"],
  driveConnection: ["google", "drive", "connection"],
  driveStreamAccess: ["google", "drive", "stream-access"],
  keptRecordings: ["media", "purge-kept"],
} as const;

export function useLiveCalls() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.liveCalls,
    queryFn: ({ signal }) => api.liveCalls(null, signal),
    refetchInterval: REFRESH_MS,
  });
}

/**
 * Each source kind's device source, as the app's `DeviceSource::of` maps it: the kind itself when
 * the generated `DeviceSource` names it, else null. The type fixes every entry, so a source added
 * on either side fails the typecheck. The app owns the pause of a device source; the server never
 * holds it.
 */
const DEVICE_SOURCE_OF: { readonly [Kind in SourceKind]: Kind extends DeviceSource ? Kind : null } =
  {
    meet: "meet",
    "slack-huddle": "slack-huddle",
    "google-calendar": null,
    "mc-legacy": null,
    "call-audio": null,
  };

export function isDeviceSource(source: SourceKind): source is DeviceSource {
  return DEVICE_SOURCE_OF[source] !== null;
}

/** What a window outside the app answers to a device source switch: only the app holds it. */
export const DEVICE_PAUSE_OUTSIDE_APP =
  "Pause this source in the lifefs app on the Mac that records it.";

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

export function useDriveConnection() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.driveConnection,
    queryFn: ({ signal }) => api.driveConnection(null, signal),
  });
}

export function useDriveStreamAccess() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.driveStreamAccess,
    queryFn: ({ signal }) => api.driveStreamAccess(null, signal),
  });
}

/** A purge pass hashes every file of a call, so its outcome lands seconds to minutes later. */
const KEPT_POLL_MS = 15_000;

export function useKeptRecordings() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.keptRecordings,
    queryFn: ({ signal }) => api.keptRecordings(null, signal),
    // Only a purge pass changes the list, and with nothing kept there is nothing to watch.
    refetchInterval: (query) => ((query.state.data?.length ?? 0) > 0 ? KEPT_POLL_MS : false),
  });
}

/** Runs the media purge pass on this Mac now. The kept list rereads on its own poll. */
export function useRetryPurge() {
  return useMutation({
    mutationFn: () =>
      isTauri()
        ? commands.retryMediaPurge()
        : Promise.reject(new Error("Only the lifefs app on the Mac can run the purge again.")),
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
    // call already recording goes on. The server owns the pause of cloud sources and refuses
    // the others, so a browser window answers a device source itself.
    mutationFn: (change: { readonly source: SourceKind; readonly isPaused: boolean }) => {
      if (!isDeviceSource(change.source)) return api.setSourcePaused(change);
      if (!isTauri()) return Promise.reject(new Error(DEVICE_PAUSE_OUTSIDE_APP));
      return commands.setDevicePause(change.source, change.isPaused);
    },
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
  const state = filledState(query);
  return state.status === "ready" && isEmpty(state.value) ? { status: "empty" } : state;
}

/** Maps a query that always has a value once it loads, such as one settings file. */
export function filledState<T>(query: UseQueryResult<T>): FilledAsyncState<T> {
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
      return { status: "ready", value: query.data };
  }
}
