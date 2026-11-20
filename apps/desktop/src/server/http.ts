// The server API of the tray, Settings and the inspector, over `transport`.
import type { ServerApi } from "./api";
import {
  callTransitions,
  callViews,
  debugBundle,
  type InspectorCall,
  jobTransitions,
  jobViews,
  journey,
  recentCallViews,
} from "./inspector-schema";
import { recentNotesOf } from "./recent-notes";
import { agentHealth, liveCalls, notesSettings, sourcesHealth } from "./schema";
import { act, parse, read, send } from "./transport";

const segment = encodeURIComponent;

/** Open calls and calls with no note yet are dropped from Last notes, so ask for more than shown. */
const RECENT_CALL_WINDOW = 20;

/** Calls in the inspector's list: every live call, then the most recent ended ones. */
const INSPECTOR_CALL_LIMIT = 30;

async function inspectorCalls(signal?: AbortSignal): Promise<InspectorCall[]> {
  const [live, recent] = await Promise.all([
    read("/calls/live", callViews, signal),
    read(`/calls/recent?limit=${String(INSPECTOR_CALL_LIMIT)}`, recentCallViews, signal),
  ]);
  const recentIds = new Set(recent.map((entry) => entry.call.id));
  const liveOnly = live
    .filter((call) => !recentIds.has(call.id))
    .map((call): InspectorCall => ({ call, meetingId: null }));
  const listed = recent.map(
    (entry): InspectorCall => ({ call: entry.call, meetingId: entry.meeting_id ?? null }),
  );
  return [...liveOnly, ...listed];
}

/** The server API over HTTP. */
export function httpServerApi(): ServerApi {
  return {
    liveCalls: (_params, signal) => read("/calls/live", liveCalls, signal),
    stopCall: ({ callId }) => act("POST", `/calls/${segment(callId)}/stop`),
    recentNotes: async ({ limit }, signal) =>
      recentNotesOf(
        await read(`/calls/recent?limit=${String(RECENT_CALL_WINDOW)}`, recentCallViews, signal),
        limit,
      ),
    sourcesHealth: (_params, signal) => read("/sources/health", sourcesHealth, signal),
    setSourcePaused: ({ source, isPaused }) =>
      act("POST", `/sources/${segment(source)}/${isPaused ? "pause" : "resume"}`),
    retryJob: ({ jobId }) => act("POST", `/jobs/${segment(jobId)}/retry`),
    notesSettings: (_params, signal) => read("/settings/notes", notesSettings, signal),
    setNotesFolder: async ({ folder }) =>
      parse(notesSettings, await send("PUT", "/settings/notes", { folder })),
    agentHealth: (_params, signal) => read("/agents/health", agentHealth, signal),
    inspectorCalls: (_params, signal) => inspectorCalls(signal),
    callTransitions: ({ callId }, signal) =>
      read(`/calls/${segment(callId)}/transitions`, callTransitions, signal),
    jobs: ({ state }, signal) =>
      read(state === null ? "/jobs" : `/jobs?state=${state}`, jobViews, signal),
    jobTransitions: ({ jobId }, signal) =>
      read(`/jobs/${String(jobId)}/transitions`, jobTransitions, signal),
    journey: ({ subject }, signal) => read(`/debug/journey/${segment(subject)}`, journey, signal),
    debugBundle: (_params, signal) => read("/debug/bundle", debugBundle, signal),
  };
}
