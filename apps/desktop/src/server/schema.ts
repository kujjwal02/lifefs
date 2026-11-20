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
