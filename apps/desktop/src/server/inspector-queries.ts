// Server state for the inspector. Every query refetches on a short timer; a transition list is
// keyed by the row's `updated_at`, so it is fetched again only when the row changed.
import { keepPreviousData, useQueries, useQuery } from "@tanstack/react-query";
import type { InspectorCall, JobState, JobView } from "./inspector-schema";
import { useServerApi } from "./queries";

/** How often the inspector rereads the server. The live stream is this fresh. */
export const INSPECTOR_REFRESH_MS = 2_000;
/** A transition list for an old `updated_at` is dropped after this long. */
const STALE_LIST_MS = 60_000;

export function useInspectorCalls() {
  const api = useServerApi();
  return useQuery({
    queryKey: ["calls", "inspector"],
    queryFn: ({ signal }) => api.inspectorCalls(null, signal),
    refetchInterval: INSPECTOR_REFRESH_MS,
  });
}

export function useJobs(state: JobState | null) {
  const api = useServerApi();
  return useQuery({
    queryKey: ["jobs", "list", state],
    queryFn: ({ signal }) => api.jobs({ state }, signal),
    refetchInterval: INSPECTOR_REFRESH_MS,
  });
}

/** Transitions for every call in `calls`, fetched when a call's `updated_at` changes. */
export function useCallTransitionLists(calls: readonly InspectorCall[]) {
  const api = useServerApi();
  return useQueries({
    queries: calls.map(({ call }) => ({
      queryKey: ["calls", "transitions", call.id, call.updated_at],
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api.callTransitions({ callId: call.id }, signal),
      staleTime: Number.POSITIVE_INFINITY,
      gcTime: STALE_LIST_MS,
      // The list stays on screen while the changed row's list loads.
      placeholderData: keepPreviousData,
    })),
  });
}

/** Transitions for every job in `jobs`, fetched when a job's `updated_at` changes. */
export function useJobTransitionLists(jobs: readonly JobView[]) {
  const api = useServerApi();
  return useQueries({
    queries: jobs.map((job) => ({
      queryKey: ["jobs", "transitions", job.id, job.updated_at],
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api.jobTransitions({ jobId: job.id }, signal),
      staleTime: Number.POSITIVE_INFINITY,
      gcTime: STALE_LIST_MS,
      // The list stays on screen while the changed row's list loads.
      placeholderData: keepPreviousData,
    })),
  });
}

/** The journey for a call, read on demand by Copy journey and Dump bundle. */
export function useJourneyReader() {
  const api = useServerApi();
  return (subject: string) => api.journey({ subject });
}
