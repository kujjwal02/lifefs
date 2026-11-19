// The snapshot a debug bundle holds: ids, states, transitions and error kinds. It carries no
// titles, no caption text and no session ids, so the folder is safe to attach to a report.
import type { ServerApi } from "../server/api";
import type { InspectorCall, JobView } from "../server/inspector-schema";

/** Jobs the bundle lists in a state that is still moving, plus the jobs of the listed calls. */
const BUSY_STATES: readonly JobView["state"][] = ["queued", "leased", "waiting_retry", "failed"];

function isBundled(job: JobView, meetingIds: ReadonlySet<string>): boolean {
  return BUSY_STATES.includes(job.state) || meetingIds.has(job.meeting_id);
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
  const [callEntries, jobEntries] = await Promise.all([
    Promise.all(calls.map((entry) => callEntry(entry, api))),
    Promise.all(
      bundledJobs.map(async (job) => ({
        ...job,
        transitions: await api.jobTransitions({ jobId: job.id }),
      })),
    ),
  ]);
  return JSON.stringify({
    generated_at: new Date().toISOString(),
    calls: callEntries,
    jobs: jobEntries,
  });
}
