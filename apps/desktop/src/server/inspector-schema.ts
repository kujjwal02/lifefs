// The replies only the inspector reads: calls with their transitions, jobs, the journey and the
// debug bundle, as the generated API types name them.
import type { components } from "@lifefs/api-client";

type Schemas = components["schemas"];

type CallView = Schemas["CallView"];

export type CallState = Schemas["CallTransitionView"]["from"];

/** A call as the inspector lists it: the call and the meeting its end made. */
export interface InspectorCall {
  readonly call: CallView;
  readonly meetingId: string | null;
}

export type CallTransition = Schemas["CallTransitionView"];

export type JobState = Schemas["JobView"]["state"];

export type JobKind = Schemas["JobView"]["kind"];

export type JobView = Schemas["JobView"];

export type JobTransition = Schemas["JobTransitionView"];

export type Journey = Schemas["JourneyView"];

/** The server's `DebugBundleView`. The inspector writes it to the bundle folder as it came. */
export type DebugBundle = Schemas["DebugBundleView"];
