// The snapshot a debug bundle holds: ids, states, transitions and error kinds. It carries no
// titles, no caption text and no session ids, so the folder is safe to attach to a report.
import type { ServerApi } from "../server/api";
import type { InspectorCall, JobView } from "../server/inspector-schema";

/** Jobs the bundle lists in a state that is still moving, plus the jobs of the listed calls. */
const BUSY_STATES: readonly JobView["state"][] = ["queued", "leased", "waiting_retry", "failed"];

function isBundled(job: JobView, meetingIds: ReadonlySet<string>): boolean {
  return BUSY_STATES.includes(job.state) || meetingIds.has(job.meeting_id);
}

/** The server refuses a fan-out of about 65 requests, so the snapshot sends this many at once. */
const MAX_PARALLEL_REQUESTS = 4;

/**
 * Runs `tasks` with at most `MAX_PARALLEL_REQUESTS` in flight. The first failure stops new
 * requests and rejects, so the caller never holds a partial snapshot. A queue this small does
 * not justify a dependency.
 */
async function runLimited<T>(tasks: readonly (() => Promise<T>)[]): Promise<T[]> {
  const outcomes: T[] = [];
  const failures: unknown[] = [];
  const queue = tasks.entries();
  const worker = async () => {
    for (const [index, task] of queue) {
      if (failures.length > 0) return;
      try {
        outcomes[index] = await task();
      } catch (error) {
        failures.push(error);
      }
    }
  };
  await Promise.all(Array.from({ length: MAX_PARALLEL_REQUESTS }, worker));
  const [failure] = failures;
  if (failures.length > 0) {
    const reason = failure instanceof Error ? failure.message : "a request failed";
    throw new Error(`Bundle not written: a server request failed (${reason}). Try again.`);
  }
  return outcomes;
}

function callEntry(entry: InspectorCall, api: ServerApi) {
  const { call } = entry;
  return api.callTransitions({ callId: call.id }).then((transitions) => ({
    id: call.id,
    source: call.source,
    state: call.status.state,
    end_reason: call.status.state === "ended" ? call.status.reason : null,
    started_at: call.started_at,
    updated_at: call.updated_at,
    observation_count: call.observation_count,
    meeting_id: entry.meetingId,
    transitions,
  }));
}

export async function snapshotText(api: ServerApi): Promise<string> {
  const [calls, jobs] = await Promise.all([api.inspectorCalls(null), api.jobs({ state: null })]);
  const meetingIds = new Set(
    calls.flatMap((entry) => (entry.meetingId === null ? [] : [entry.meetingId])),
  );
  const bundledJobs = jobs.filter((job) => isBundled(job, meetingIds));
  const callEntries = await runLimited(calls.map((entry) => () => callEntry(entry, api)));
  const jobEntries = await runLimited(
    bundledJobs.map((job) => async () => ({
      ...job,
      transitions: await api.jobTransitions({ jobId: job.id }),
    })),
  );
  return JSON.stringify({
    generated_at: new Date().toISOString(),
    calls: callEntries,
    jobs: jobEntries,
  });
}
