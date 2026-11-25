// The server API of the tray, Settings and the inspector, through the generated client.
import { ServerFailure, type ServerApi } from "./api";
import type { InspectorCall } from "./inspector-schema";
import type { CallMediaView, DriveStreamAccess, KeptRecording, LiveCall } from "./schema";
import { settingsHttp } from "./settings-http";
import { lifefsClient, replyOf } from "./transport";

/** Calls in the inspector's list: every live call, then the most recent ended ones. */
const INSPECTOR_CALL_LIMIT = 30;

type CallView = Awaited<ReturnType<typeof liveCallViews>>[number];

async function liveCallViews(signal: AbortSignal | null) {
  const client = await lifefsClient();
  return replyOf(client.GET("/calls/live", { signal }));
}

/** A live call the server lists as ended is a broken reply, not a row to show. */
function liveCallOf(view: CallView): LiveCall {
  const { status } = view;
  switch (status.state) {
    case "detected":
    case "recording":
    case "paused":
      return { ...view, status };
    case "ended":
      throw new ServerFailure("bad_reply", "The server listed an ended call as live.");
  }
}

/** The kept list holds kept records only; any other is a broken reply, not a row to show. */
function keptRecordingOf(view: CallMediaView): KeptRecording {
  switch (view.local_files) {
    case "kept":
      return view;
    case "on_disk":
    case "delete_due":
    case "deleted":
    case "erase_due":
    case "erased":
      throw new ServerFailure("bad_reply", "The server listed a recording it did not keep.");
  }
}

/** The inspector names a job by its number as text, from its window URL. */
function jobNumber(jobId: string): number {
  const number = Number(jobId);
  if (!Number.isSafeInteger(number) || number < 0) {
    throw new ServerFailure("not_found", `No job has the number "${jobId}".`);
  }
  return number;
}

async function inspectorCalls(signal: AbortSignal | null): Promise<InspectorCall[]> {
  const client = await lifefsClient();
  const query = { limit: INSPECTOR_CALL_LIMIT };
  const [live, recent] = await Promise.all([
    liveCallViews(signal),
    replyOf(client.GET("/calls/recent", { params: { query }, signal })),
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

async function driveStreamAccess(signal: AbortSignal | null): Promise<DriveStreamAccess> {
  const client = await lifefsClient();
  const reply = await replyOf(client.GET("/google/drive/stream-access", { signal }));
  return reply.access;
}

async function keptRecordings(signal: AbortSignal | null): Promise<KeptRecording[]> {
  const client = await lifefsClient();
  const kept = await replyOf(client.GET("/media/purge-kept", { signal }));
  return kept.map(keptRecordingOf);
}

/** The server API over HTTP. */
export function httpServerApi(): ServerApi {
  return {
    liveCalls: async (_params, signal) => (await liveCallViews(signal ?? null)).map(liveCallOf),
    sourcesHealth: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/sources/health", { signal: signal ?? null })),
    setSourcePaused: async ({ source, isPaused }) => {
      const client = await lifefsClient();
      const params = { path: { source } };
      const sent = isPaused
        ? client.POST("/sources/{source}/pause", { params })
        : client.POST("/sources/{source}/resume", { params });
      await replyOf(sent);
      return null;
    },
    retryJob: async ({ jobId }) => {
      const client = await lifefsClient();
      const params = { path: { job_id: jobNumber(jobId) } };
      await replyOf(client.POST("/jobs/{job_id}/retry", { params }));
      return null;
    },
    driveConnection: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/google/drive/connection", { signal: signal ?? null })),
    driveStreamAccess: (_params, signal) => driveStreamAccess(signal ?? null),
    keptRecordings: (_params, signal) => keptRecordings(signal ?? null),
    notesSettings: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/settings/notes", { signal: signal ?? null })),
    setNotesFolder: async ({ folder }) =>
      replyOf((await lifefsClient()).PUT("/settings/notes", { body: { folder } })),
    ...settingsHttp(),
    agentHealth: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/agents/health", { signal: signal ?? null })),
    inspectorCalls: (_params, signal) => inspectorCalls(signal ?? null),
    callTransitions: async ({ callId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { call_id: callId } };
      const sent = client.GET("/calls/{call_id}/transitions", { params, signal: signal ?? null });
      return replyOf(sent);
    },
    jobs: async ({ state }, signal) => {
      const client = await lifefsClient();
      const params = { query: state === null ? {} : { state } };
      return replyOf(client.GET("/jobs", { params, signal: signal ?? null }));
    },
    jobTransitions: async ({ jobId }, signal) => {
      const client = await lifefsClient();
      const params = { path: { job_id: jobId } };
      return replyOf(client.GET("/jobs/{job_id}/transitions", { params, signal: signal ?? null }));
    },
    journey: async ({ subject }, signal) => {
      const client = await lifefsClient();
      const params = { path: { subject } };
      return replyOf(client.GET("/debug/journey/{subject}", { params, signal: signal ?? null }));
    },
    debugBundle: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/debug/bundle", { signal: signal ?? null })),
  };
}
