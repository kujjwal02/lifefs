// Synthetic calls, jobs and transitions for the inspector's `?scenario=` worlds. Ids and
// titles are examples. Retry moves the failed job to queued, as the server does.
import { MockError } from "@lifefs/ui/mock";
import type { ServerOperations } from "./api";
import type {
  CallTransition,
  InspectorCall,
  JobTransition,
  JobView,
  Journey,
} from "./inspector-schema";

const LIVE_CALL = "0a1b2c3d-0000-4000-8000-000000000001";
const SYNC_CALL = "0a1b2c3d-0000-4000-8000-000000000002";
const VENDOR_CALL = "0a1b2c3d-0000-4000-8000-000000000003";
const SYNC_MEETING = "5e5e5e5e-0000-4000-8000-000000000002";
const VENDOR_MEETING = "5e5e5e5e-0000-4000-8000-000000000003";

function minutesAgo(minutes: number, seconds = 0): string {
  return new Date(Date.now() - minutes * 60_000 - seconds * 1_000).toISOString();
}

function calls(): InspectorCall[] {
  return [
    {
      meetingId: null,
      call: {
        id: LIVE_CALL,
        source: "slack-huddle",
        title: "Design review",
        status: { state: "recording", last_heard_at: minutesAgo(0, 4) },
        started_at: minutesAgo(23),
        updated_at: minutesAgo(0, 4),
        session_id: "huddle-1",
        session_ids: ["huddle-1"],
        observation_count: 412,
      },
    },
    {
      meetingId: SYNC_MEETING,
      call: {
        id: SYNC_CALL,
        source: "meet",
        title: "Weekly sync",
        status: { state: "ended", reason: "left", ended_at: minutesAgo(40) },
        started_at: minutesAgo(71),
        updated_at: minutesAgo(40),
        session_id: "meet-2",
        session_ids: ["meet-2"],
        observation_count: 538,
      },
    },
    {
      meetingId: VENDOR_MEETING,
      call: {
        id: VENDOR_CALL,
        source: "meet",
        title: "Vendor call · renewal",
        status: { state: "ended", reason: "idle", ended_at: minutesAgo(95) },
        started_at: minutesAgo(130),
        updated_at: minutesAgo(95),
        session_id: "meet-3",
        session_ids: ["meet-3"],
        observation_count: 204,
      },
    },
  ];
}

function callTransitionsOf(callId: string): CallTransition[] {
  const step = (
    from: CallTransition["from"],
    to: CallTransition["to"],
    cause: CallTransition["cause"],
    at: string,
  ): CallTransition => ({ from, to, cause, at, event: {} });
  const byCall: Readonly<Record<string, readonly CallTransition[]>> = {
    [LIVE_CALL]: [
      step("detected", "recording", "heard", minutesAgo(23)),
      step("recording", "paused", "pause_requested", minutesAgo(9)),
      step("paused", "recording", "resume_requested", minutesAgo(7)),
    ],
    [SYNC_CALL]: [
      step("detected", "recording", "heard", minutesAgo(71)),
      step("recording", "paused", "pause_requested", minutesAgo(55)),
      step("paused", "recording", "resume_requested", minutesAgo(52)),
      step("recording", "ended", "source_ended", minutesAgo(40)),
    ],
    [VENDOR_CALL]: [
      step("detected", "recording", "heard", minutesAgo(130)),
      step("recording", "ended", "idle_checked", minutesAgo(95)),
    ],
  };
  const found = byCall[callId];
  if (found === undefined) throw new MockError("not_found", "No call has this id.");
  return [...found];
}

function job(
  id: number,
  meetingId: string,
  kind: JobView["kind"],
  state: JobView["state"],
  attempts: number,
  updatedMinutesAgo: number,
  failureKind: JobView["failure_kind"] | "none" = "none",
): JobView {
  const view: JobView = {
    id,
    meeting_id: meetingId,
    kind,
    state,
    attempts,
    input_revision: 1,
    due_at: null,
    updated_at: minutesAgo(updatedMinutesAgo),
  };
  return failureKind === "none" ? view : { ...view, failure_kind: failureKind };
}

function jobList(): JobView[] {
  return [
    job(11, SYNC_MEETING, "transcribe", "succeeded", 1, 39),
    job(12, SYNC_MEETING, "match_calendar", "succeeded", 1, 39),
    job(13, SYNC_MEETING, "extract", "failed", 3, 36, "transient"),
    job(14, SYNC_MEETING, "render_note", "succeeded", 1, 36),
    job(21, VENDOR_MEETING, "transcribe", "succeeded", 1, 94),
    job(22, VENDOR_MEETING, "match_calendar", "leased", 0, 1),
    job(23, VENDOR_MEETING, "extract", "leased", 1, 1),
    job(24, VENDOR_MEETING, "render_note", "queued", 0, 94),
  ];
}

function jobTransitionsOf(job: JobView): JobTransition[] {
  const step = (
    from: JobTransition["from"],
    to: JobTransition["to"],
    cause: JobTransition["cause"],
    at: string,
  ): JobTransition => ({ from, to, cause, at });
  switch (job.state) {
    case "failed":
      return [
        step("queued", "leased", "lease_taken", minutesAgo(41)),
        step("leased", "waiting_retry", "step_failed", minutesAgo(39)),
        step("waiting_retry", "leased", "retry_due", minutesAgo(38)),
        step("leased", "failed", "step_failed", minutesAgo(36)),
      ];
    case "succeeded":
      return [
        step("queued", "leased", "lease_taken", minutesAgo(41)),
        step("leased", "succeeded", "step_succeeded", minutesAgo(39)),
      ];
    case "leased":
      return [step("queued", "leased", "lease_taken", minutesAgo(1))];
    case "queued":
    case "waiting_retry":
    case "cancelled":
      return [];
  }
}

function journeyOf(subject: string, jobs: JobView[]): Journey {
  const found = calls().find((entry) => entry.call.id === subject);
  if (found === undefined) throw new MockError("not_found", "No meeting has this id.");
  const meetingJobs = jobs.filter((entry) => entry.meeting_id === found.meetingId);
  return {
    call_id: found.call.id,
    meetings:
      found.meetingId === null
        ? []
        : [{ id: found.meetingId, started_at: found.call.started_at, input_revision: 1 }],
    observed: [
      {
        source: found.call.source,
        line_count: found.call.observation_count,
        first_observed_at: found.call.started_at,
        last_observed_at: found.call.updated_at,
        first_received_at: found.call.started_at,
        last_received_at: found.call.updated_at,
      },
    ],
    jobs: meetingJobs.map((entry) => ({ job: entry, transitions: jobTransitionsOf(entry) })),
  };
}

type InspectorOperations = Pick<
  ServerOperations,
  | "inspectorCalls"
  | "callTransitions"
  | "jobs"
  | "jobTransitions"
  | "journey"
  | "retryJob"
  | "debugBundle"
>;

type Handlers = {
  readonly [K in keyof InspectorOperations]: (
    params: InspectorOperations[K]["params"],
  ) => InspectorOperations[K]["output"];
};

export function inspectorHandlers(isPopulated: boolean): Handlers {
  let jobs = isPopulated ? jobList() : [];
  return {
    inspectorCalls: () => (isPopulated ? calls() : []),
    callTransitions: ({ callId }) => callTransitionsOf(callId),
    jobs: ({ state }) => jobs.filter((entry) => state === null || entry.state === state),
    jobTransitions: ({ jobId }) => {
      const found = jobs.find((entry) => entry.id === jobId);
      if (found === undefined) throw new MockError("not_found", "No job has this id.");
      return jobTransitionsOf(found);
    },
    journey: ({ subject }) => journeyOf(subject, jobs),
    debugBundle: () => ({
      generated_at: new Date().toISOString(),
      calls: (isPopulated ? calls() : []).map(({ call, meetingId }) => ({
        ...call,
        meeting_id: meetingId,
        note: meetingId === null ? "call_open" : "note_ready",
        transitions: callTransitionsOf(call.id),
      })),
      jobs: jobs.map((entry) => ({ job: entry, transitions: jobTransitionsOf(entry) })),
      sources: [],
      server_log: { kept: "stderr" },
    }),
    retryJob: ({ jobId }) => {
      const target = jobs.find((entry) => String(entry.id) === jobId);
      if (target?.state !== "failed") {
        throw new MockError("conflict", "The job is not in a state that takes a retry.");
      }
      jobs = jobs.map((entry) =>
        entry.id === target.id
          ? job(entry.id, entry.meeting_id, entry.kind, "queued", entry.attempts, 0)
          : entry,
      );
      return null;
    },
  };
}
