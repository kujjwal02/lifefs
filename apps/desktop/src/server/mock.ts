// Synthetic server worlds for `?scenario=`, so every state renders without a server. Names and
// paths are examples.
import {
  createMockEngine,
  type DataScenario,
  type MockHandlers,
  type Scenario,
} from "@lifefs/ui/mock";
import type { ServerApi, ServerOperations } from "./api";
import { googleHandlers } from "./google-mock";
import { inspectorHandlers } from "./inspector-mock";
import type {
  ApiKeys,
  KeptRecording,
  LiveCall,
  NotesSettings,
  OwnerSettings,
  SettingChange,
  SourceHealth,
} from "./schema";

const FOLDER = "/Users/you/Documents/lifefs/Meetings";

function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000).toISOString();
}

function populatedCalls(): LiveCall[] {
  return [
    {
      id: "call-design-review",
      source: "slack-huddle",
      title: "Design review",
      status: { state: "recording", last_heard_at: minutesAgo(0) },
      started_at: minutesAgo(23),
      updated_at: minutesAgo(0),
      session_id: "huddle-design-review",
      session_ids: ["huddle-design-review"],
      observation_count: 412,
    },
  ];
}

function populatedSources(): SourceHealth[] {
  return [
    { source: "meet", connection: "healthy", last_synced_at: minutesAgo(2), accounts: [] },
    { source: "slack-huddle", connection: "healthy", last_synced_at: minutesAgo(0), accounts: [] },
    {
      source: "google-calendar",
      connection: "degraded",
      last_synced_at: minutesAgo(50),
      accounts: [
        { account: "work@example.com", connection: "degraded", last_synced_at: minutesAgo(50) },
        { account: "home@example.com", connection: "healthy", last_synced_at: minutesAgo(5) },
      ],
    },
  ];
}

function keptMock(
  callKey: string,
  daysOld: number,
  reason: KeptRecording["reason"],
  title?: string,
): KeptRecording {
  return {
    local_files: "kept",
    call_id: crypto.randomUUID(),
    call_key: callKey,
    ...(title === undefined ? {} : { title }),
    media_at: minutesAgo(60 * 24 * daysOld),
    state: "archived",
    marked_at: minutesAgo(60),
    reason,
    kept_at: minutesAgo(40),
  };
}

function populatedKept(): KeptRecording[] {
  return [
    keptMock("abc-defg-hij", 95, "archive_not_verified", "Weekly design sync"),
    keptMock("huddle-T0123-C0456", 92, "job_open"),
  ];
}

function changedOwner(owner: OwnerSettings, change: SettingChange): OwnerSettings {
  switch (change.field) {
    case "llm":
      return {
        ...owner,
        llm: change.value.provider === "off" ? {} : { provider: change.value.provider },
      };
    case "my_name":
      return { ...owner, my_name: change.value };
    case "time_zone":
      return {
        ...owner,
        time_zone: change.value,
        time_zone_in_effect: change.value ?? "Asia/Kolkata",
      };
    case "media_archive_enabled":
      if (change.value && owner.archive_account === "not_chosen") {
        throw new Error(
          "No Google account keeps recordings. Choose one in Settings, Storage, then turn this on.",
        );
      }
      return { ...owner, media_archive_enabled: change.value };
    case "media_purge_enabled":
      return { ...owner, media_purge_enabled: change.value };
  }
}

function handlers(scenario: DataScenario): MockHandlers<ServerOperations> {
  const isPopulated = scenario === "populated";
  const calls = isPopulated ? populatedCalls() : [];
  let sources = isPopulated ? populatedSources() : [];
  let settings: NotesSettings = { folder: FOLDER, file_name: "YYYY/MM/yyyy-mm-dd-hhmm-<title>.md" };
  let owner: OwnerSettings = {
    llm: { provider: null },
    media_archive_enabled: false,
    media_purge_enabled: false,
    time_zone_in_effect: "Asia/Kolkata",
    archive_account: isPopulated ? "chosen" : "not_chosen",
  };
  let keys: ApiKeys = { transcription_api_key: "not_set", llm_api_key: "not_set" };
  return {
    liveCalls: () => calls,
    sourcesHealth: () => sources,
    setSourcePaused: ({ source, isPaused }) => {
      sources = sources.map((health) =>
        health.source === source
          ? { ...health, connection: isPaused ? "paused" : "healthy" }
          : health,
      );
      return null;
    },
    notesSettings: () => settings,
    setNotesFolder: ({ folder }) => {
      settings = { ...settings, folder };
      return settings;
    },
    ownerSettings: () => owner,
    changeSetting: (change) => {
      owner = changedOwner(owner, change);
      return owner;
    },
    apiKeys: () => keys,
    setApiKey: ({ key, value }) => {
      if (value.trim() === "") throw new Error(`${key}: the key is blank`);
      keys = { ...keys, [key]: "set" };
      return keys;
    },
    clearApiKey: ({ key }) => {
      keys = { ...keys, [key]: "not_set" };
      return keys;
    },
    agentHealth: () => ({ runner: "Claude Code", status: "ready", checked_at: minutesAgo(1) }),
    ...googleHandlers(isPopulated),
    keptRecordings: () => (isPopulated ? populatedKept() : []),
    ...inspectorHandlers(isPopulated),
  };
}

/** The server API over the mock engine. */
export function mockServerApi(scenario: Scenario): ServerApi {
  const engine = createMockEngine<ServerOperations>({ scenario, handlers, latencyMs: 120 });
  return {
    liveCalls: (params, signal) => engine.call("liveCalls", params, signal),
    sourcesHealth: (params, signal) => engine.call("sourcesHealth", params, signal),
    setSourcePaused: (params, signal) => engine.call("setSourcePaused", params, signal),
    retryJob: (params, signal) => engine.call("retryJob", params, signal),
    notesSettings: (params, signal) => engine.call("notesSettings", params, signal),
    setNotesFolder: (params, signal) => engine.call("setNotesFolder", params, signal),
    ownerSettings: (params, signal) => engine.call("ownerSettings", params, signal),
    changeSetting: (params, signal) => engine.call("changeSetting", params, signal),
    apiKeys: (params, signal) => engine.call("apiKeys", params, signal),
    setApiKey: (params, signal) => engine.call("setApiKey", params, signal),
    clearApiKey: (params, signal) => engine.call("clearApiKey", params, signal),
    agentHealth: (params, signal) => engine.call("agentHealth", params, signal),
    googleAccounts: (params, signal) => engine.call("googleAccounts", params, signal),
    oauthClient: (params, signal) => engine.call("oauthClient", params, signal),
    setOauthClient: (params, signal) => engine.call("setOauthClient", params, signal),
    startSignIn: (params, signal) => engine.call("startSignIn", params, signal),
    signInState: (params, signal) => engine.call("signInState", params, signal),
    setAccountUse: (params, signal) => engine.call("setAccountUse", params, signal),
    setMatchOrder: (params, signal) => engine.call("setMatchOrder", params, signal),
    removeAccount: (params, signal) => engine.call("removeAccount", params, signal),
    setRecordingsKeeper: (params, signal) => engine.call("setRecordingsKeeper", params, signal),
    keptRecordings: (params, signal) => engine.call("keptRecordings", params, signal),
    inspectorCalls: (params, signal) => engine.call("inspectorCalls", params, signal),
    callTransitions: (params, signal) => engine.call("callTransitions", params, signal),
    jobs: (params, signal) => engine.call("jobs", params, signal),
    jobTransitions: (params, signal) => engine.call("jobTransitions", params, signal),
    journey: (params, signal) => engine.call("journey", params, signal),
    debugBundle: (params, signal) => engine.call("debugBundle", params, signal),
  };
}
