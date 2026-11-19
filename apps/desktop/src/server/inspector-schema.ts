// Replies of the routes only the inspector reads: calls with their transitions, jobs, and the
// journey. Each is parsed with Zod at the edge. The shapes are the server's `CallView`,
// `RecentCallView`, `CallTransitionView`, `JobView`, `JobTransitionView` and `JourneyView`.
import { z } from "zod";
import { sourceKind } from "./schema";

const timestamp = z.iso.datetime({ offset: true });

export const callState = z.enum(["detected", "recording", "paused", "ended"]);
export type CallState = z.infer<typeof callState>;

export const callEndReason = z.string().min(1);

const heardStatus = (state: "detected" | "recording" | "paused") =>
  z.object({ state: z.literal(state), last_heard_at: timestamp });

export const callStatus = z.discriminatedUnion("state", [
  heardStatus("detected"),
  heardStatus("recording"),
  heardStatus("paused"),
  z.object({ state: z.literal("ended"), reason: callEndReason, ended_at: timestamp }),
]);
export type CallStatus = z.infer<typeof callStatus>;

export const callView = z.object({
  id: z.uuid(),
  source: sourceKind,
  title: z.string().nullish(),
  status: callStatus,
  started_at: timestamp,
  updated_at: timestamp,
  session_id: z.string(),
  observation_count: z.int().nonnegative(),
});
export type CallView = z.infer<typeof callView>;

export const recentCallView = z.object({
  call: callView,
  meeting_id: z.uuid().nullish(),
  note: z.enum([
    "call_open",
    "writing_note",
    "note_ready",
    "too_short",
    "summary_failed",
    "note_failed",
    "cancelled",
  ]),
  note_path: z.string().nullish(),
  failed_job_id: z.int().nullish(),
});
export type RecentCallView = z.infer<typeof recentCallView>;
export const recentCallViews = z.array(recentCallView);
export const callViews = z.array(callView);

/** A call as the inspector lists it: the call and the meeting its end made. */
export interface InspectorCall {
  readonly call: CallView;
  readonly meetingId: string | null;
}

export const callTransition = z.object({
  at: timestamp,
  from: callState,
  to: callState,
  cause: z.string().min(1),
});
export type CallTransition = z.infer<typeof callTransition>;
export const callTransitions = z.array(callTransition);

export const jobState = z.enum([
  "queued",
  "leased",
  "waiting_retry",
  "succeeded",
  "failed",
  "cancelled",
]);
export type JobState = z.infer<typeof jobState>;

export const jobKind = z.enum(["transcribe", "match_calendar", "extract", "render_note"]);
export type JobKind = z.infer<typeof jobKind>;

export const jobView = z.object({
  id: z.int(),
  meeting_id: z.uuid(),
  kind: jobKind,
  state: jobState,
  attempts: z.int().nonnegative(),
  input_revision: z.int(),
  failure_kind: z.string().nullish(),
  due_at: timestamp.nullish(),
  updated_at: timestamp,
});
export type JobView = z.infer<typeof jobView>;
export const jobViews = z.array(jobView);

export const jobTransition = z.object({
  at: timestamp,
  from: jobState,
  to: jobState,
  cause: z.string().min(1),
});
export type JobTransition = z.infer<typeof jobTransition>;
export const jobTransitions = z.array(jobTransition);

export const journey = z.object({
  call_id: z.string(),
  meetings: z.array(z.object({ id: z.uuid(), started_at: timestamp, input_revision: z.int() })),
  observed: z.array(
    z.object({
      source: sourceKind,
      line_count: z.int().nonnegative(),
      first_observed_at: timestamp,
      last_observed_at: timestamp,
      first_received_at: timestamp,
      last_received_at: timestamp,
    }),
  ),
  jobs: z.array(z.object({ job: jobView, transitions: jobTransitions })),
});
export type Journey = z.infer<typeof journey>;

/**
 * The server's `DebugBundleView`. The inspector writes it to the bundle folder as it came, so
 * only its frame is checked here; the parts stay as the server sent them.
 */
export const debugBundle = z.looseObject({
  generated_at: timestamp,
  calls: z.array(z.unknown()),
  jobs: z.array(z.unknown()),
  sources: z.array(z.unknown()),
  server_log: z.looseObject({ kept: z.enum(["stderr", "daily_files", "unreadable"]) }),
});
export type DebugBundle = z.infer<typeof debugBundle>;
