// The replies the tray, Settings and Today read, as the generated API types name them.
import type { components } from "@lifefs/api-client";

type Schemas = components["schemas"];

/** The sources lifefs reads, as `SourceKind` serialises them (kebab-case). */
export type SourceKind = Schemas["SourceHealthView"]["source"];

type CallStatus = Schemas["CallStatus"];

/** A call that `GET /calls/live` lists: its status is never `ended`. */
export type LiveCall = Omit<Schemas["CallView"], "status"> & {
  readonly status: Exclude<CallStatus, { state: "ended" }>;
};

export type SourceConnection = Schemas["ConnectionName"];

export type SourceHealth = Schemas["SourceHealthView"];

/** The notes settings, with the folder resolved to an absolute path by the server. */
export type NotesSettings = Schemas["NotesSettingsView"];

/** The runner that writes summaries, as `AgentRunner` reports it. */
export type AgentHealth = Schemas["AgentHealthView"];

/** Whether the server's Google grant can copy recordings to Drive (decision 77). */
export type DriveConnection = Schemas["DriveConnectionReply"];

/** Why a Google grant cannot give a token. */
export type AuthProblem = Schemas["AuthProblemView"];

/** Why the media purge kept a call's files on this Mac. */
export type PurgeKeptReason = Schemas["PurgeKeptView"]["reason"];

/** A call whose files the last purge kept on this Mac, and why (decision 79). */
export interface KeptRecording {
  readonly call_key: string;
  /** The end of the capture: with `call_key` it names the call folder. */
  readonly media_at: string;
  readonly reason: PurgeKeptReason;
  readonly kept_at: string;
}
