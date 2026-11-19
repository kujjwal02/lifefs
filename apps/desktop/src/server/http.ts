// The real server, reached through the Tauri HTTP plugin so the loopback call needs no CORS. The
// base URL and device token come from the Rust side, asked once per call, so a token reread
// from the token file by Reconnect applies at once.
import type { ApiError } from "@lifefs/api-client";
import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import type { z } from "zod";
import { commands } from "../gen/bindings";
import { type ServerApi, ServerFailure } from "./api";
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

export type Method = "GET" | "POST" | "PUT" | "DELETE";

async function failureFrom(response: Response): Promise<ServerFailure> {
  if (response.status === 401 || response.status === 403) {
    return new ServerFailure(
      "refused",
      "The server refused this Mac's device token. Add a new token, then reconnect.",
    );
  }
  const notBuilt = new ServerFailure(
    "not_built",
    "This server does not have this view yet. Update the server.",
  );
  if (response.status === 405) return notBuilt;
  const reply: unknown = await response.json().catch(() => null);
  const message: unknown =
    typeof reply === "object" && reply !== null ? Reflect.get(reply, "message") : undefined;
  const apiMessage: ApiError["message"] | undefined =
    typeof message === "string" ? message : undefined;
  if (response.status === 404) {
    // A route this server lacks answers 404 with no error body; a missing record names itself.
    return apiMessage === undefined ? notBuilt : new ServerFailure("not_found", apiMessage);
  }
  return new ServerFailure(
    "bad_reply",
    apiMessage ?? `The server answered ${String(response.status)}.`,
  );
}

/** Sends one request with the device token and returns the reply once its status is known. */
export async function request(
  method: Method,
  path: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<Response> {
  const connection = await commands.serverConnection();
  if (connection.status === "no_token") {
    throw new ServerFailure(
      "no_token",
      "This Mac has no device token file yet. Write one to ~/.config/lifefs/device.token, then reconnect.",
    );
  }
  if (connection.status === "token_file_exposed") {
    throw new ServerFailure(
      "token_file_exposed",
      `The device token file is readable by other users or owned by another user. Make it yours with mode 600: chmod 600 ${connection.path}`,
    );
  }
  const headers: Record<string, string> = { Authorization: `Bearer ${connection.token}` };
  const init: RequestInit = { method, headers };
  if (signal !== undefined) init.signal = signal;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  const response = await tauriFetch(`${connection.base_url}${path}`, init).catch(() => {
    throw new ServerFailure(
      "unreachable",
      "The lifefs server is not running. Start it, then try again.",
    );
  });
  if (!response.ok) throw await failureFrom(response);
  return response;
}

export async function send(
  method: Method,
  path: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<unknown> {
  const response = await request(method, path, body, signal);
  return response.status === 204 ? null : response.json();
}

export async function read<T>(
  path: string,
  schema: z.ZodType<T>,
  signal?: AbortSignal,
): Promise<T> {
  const reply = await send("GET", path, undefined, signal);
  return parse(schema, reply);
}

export async function act(method: Method, path: string, body?: unknown): Promise<null> {
  await send(method, path, body);
  return null;
}

export function parse<T>(schema: z.ZodType<T>, reply: unknown): T {
  const parsed = schema.safeParse(reply);
  if (!parsed.success) {
    throw new ServerFailure(
      "bad_reply",
      "The server sent a reply this app cannot read. Update lifefs.",
    );
  }
  return parsed.data;
}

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
