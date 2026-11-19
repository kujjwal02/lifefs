// Synthetic server worlds for `?scenario=`, so every state renders without a server. Names and
// paths are examples.
import {
  createMockEngine,
  type DataScenario,
  type MockHandlers,
  type Scenario,
} from "@lifefs/ui/mock";
import type { ServerApi, ServerOperations } from "./api";
import { inspectorHandlers } from "./inspector-mock";
import type { LiveCall, NotesSettings, RecentNote, SourceHealth } from "./schema";

const FOLDER = "/Users/you/Documents/lifefs/Meetings";

function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000).toISOString();
}

function notePath(title: string): string {
  return `${FOLDER}/2026/11/2026-11-19-1030-${title.toLowerCase().replaceAll(" ", "-")}.md`;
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

function populatedNotes(): RecentNote[] {
  const ready = (title: string, endedMinutesAgo: number): RecentNote => ({
    meeting_id: title.toLowerCase().replaceAll(" ", "-"),
    title,
    ended_at: minutesAgo(endedMinutesAgo),
    note: { state: "ready", path: notePath(title) },
  });
  return [
    ready("Weekly sync", 40),
    ready("Vendor call · renewal", 95),
    {
      meeting_id: "one-on-one",
      title: "1:1 Priya",
      ended_at: minutesAgo(4),
      note: { state: "writing" },
    },
    {
      meeting_id: "standup",
      title: "Standup",
      ended_at: minutesAgo(180),
      note: { state: "too_short" },
    },
    {
      meeting_id: "hiring-debrief",
      title: "Hiring loop debrief",
      ended_at: minutesAgo(260),
      note: { state: "summary_failed", path: notePath("Hiring loop debrief"), job_id: "job-77" },
    },
    {
      meeting_id: "budget-review",
      title: "Budget review",
      ended_at: minutesAgo(300),
      note: { state: "note_failed", job_id: "job-81" },
    },
  ];
}

function populatedSources(): SourceHealth[] {
  return [
    { source: "meet", connection: "healthy", last_synced_at: minutesAgo(2) },
    { source: "slack-huddle", connection: "healthy", last_synced_at: minutesAgo(0) },
    { source: "google-calendar", connection: "degraded", last_synced_at: minutesAgo(50) },
  ];
}

function handlers(scenario: DataScenario): MockHandlers<ServerOperations> {
  const isPopulated = scenario === "populated";
  let calls = isPopulated ? populatedCalls() : [];
  const notes = isPopulated ? populatedNotes() : [];
  let sources = isPopulated ? populatedSources() : [];
  let settings: NotesSettings = { folder: FOLDER, file_name: "YYYY/MM/yyyy-mm-dd-hhmm-<title>.md" };
  return {
    liveCalls: () => calls,
    stopCall: ({ callId }) => {
      calls = calls.filter((call) => call.id !== callId);
      return null;
    },
    recentNotes: ({ limit }) => notes.slice(0, limit),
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
    agentHealth: () => ({ runner: "Claude Code", status: "ready", checked_at: minutesAgo(1) }),
    ...inspectorHandlers(isPopulated),
  };
}

/** The server API over the mock engine. */
export function mockServerApi(scenario: Scenario): ServerApi {
  const engine = createMockEngine<ServerOperations>({ scenario, handlers, latencyMs: 120 });
  return {
    liveCalls: (params, signal) => engine.call("liveCalls", params, signal),
    stopCall: (params, signal) => engine.call("stopCall", params, signal),
    recentNotes: (params, signal) => engine.call("recentNotes", params, signal),
    sourcesHealth: (params, signal) => engine.call("sourcesHealth", params, signal),
    setSourcePaused: (params, signal) => engine.call("setSourcePaused", params, signal),
    retryJob: (params, signal) => engine.call("retryJob", params, signal),
    notesSettings: (params, signal) => engine.call("notesSettings", params, signal),
    setNotesFolder: (params, signal) => engine.call("setNotesFolder", params, signal),
    agentHealth: (params, signal) => engine.call("agentHealth", params, signal),
    inspectorCalls: (params, signal) => engine.call("inspectorCalls", params, signal),
    callTransitions: (params, signal) => engine.call("callTransitions", params, signal),
    jobs: (params, signal) => engine.call("jobs", params, signal),
    jobTransitions: (params, signal) => engine.call("jobTransitions", params, signal),
    journey: (params, signal) => engine.call("journey", params, signal),
    debugBundle: (params, signal) => engine.call("debugBundle", params, signal),
  };
}
