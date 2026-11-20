// How the desktop reaches the real server: through the Tauri HTTP plugin, so the loopback call
// needs no CORS. The base URL and device token come from the Rust side, asked once per request,
// so a token reread from the token file by Reconnect applies at once.
import type { ApiError, paths } from "@lifefs/api-client";
import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import createClient, { type Client } from "openapi-fetch";
import { z } from "zod";
import { commands } from "../gen/bindings";
import { ServerFailure } from "./api";

type Method = "GET" | "POST" | "PUT" | "DELETE";

interface Connection {
  readonly baseUrl: string;
  readonly token: string;
}

async function connection(): Promise<Connection> {
  const known = await commands.serverConnection();
  switch (known.status) {
    case "no_token":
      throw new ServerFailure(
        "no_token",
        "This Mac has no device token file yet. Write one to ~/.config/lifefs/device.token, then choose Reconnect to server in the lifefs menu.",
      );
    case "token_file_exposed":
      throw new ServerFailure(
        "token_file_exposed",
        `The device token file is readable by other users or owned by another user. Make it yours with mode 600: chmod 600 ${known.path}, then choose Reconnect to server in the lifefs menu.`,
      );
    case "ready":
      return { baseUrl: known.base_url, token: known.token };
  }
}

// The error body is the server's contract; the schema is checked against the generated type,
// so a renamed field fails the typecheck, not the screen.
const apiError = z.object({
  code: z.enum([
    "invalid_params",
    "unauthenticated",
    "forbidden",
    "not_found",
    "conflict",
    "unavailable",
    "timeout",
    "cancelled",
    "internal",
  ]),
  message: z.string(),
}) satisfies z.ZodType<ApiError>;

const notBuilt = () =>
  new ServerFailure("not_built", "This server does not have this view yet. Update the server.");

/** The failure a refused request names. `body` is the parsed error body, if any. */
function failureOf(status: number, body: unknown): ServerFailure {
  if (status === 401 || status === 403) {
    return new ServerFailure(
      "refused",
      "The server refused this Mac's device token. Add a new token, then choose Reconnect to server in the lifefs menu.",
    );
  }
  const named = apiError.safeParse(body);
  // A route this server lacks answers 404 or 405 with no error body; a missing record names itself.
  if (!named.success) {
    return status === 404 || status === 405
      ? notBuilt()
      : new ServerFailure("bad_reply", `The server answered ${String(status)}.`);
  }
  switch (named.data.code) {
    case "not_found":
      return new ServerFailure("not_found", named.data.message);
    case "conflict":
    case "invalid_params":
    case "unauthenticated":
    case "forbidden":
    case "unavailable":
    case "timeout":
    case "cancelled":
    case "internal":
      return new ServerFailure("bad_reply", named.data.message);
  }
}

const unreachable = () =>
  new ServerFailure("unreachable", "The lifefs server is not running. Start it, then try again.");

/** The plugin's fetch reads the abort signal from `init` only, so it is passed again. */
async function pluginFetch(request: Request): Promise<Response> {
  return tauriFetch(request, { signal: request.signal }).catch((error: unknown) => {
    // An aborted request is the caller's own doing, not a server that went away.
    if (request.signal.aborted) throw error;
    throw unreachable();
  });
}

type LifefsClient = Client<paths>;

/** The generated client, with this Mac's token. Make one per request. */
export async function lifefsClient(): Promise<LifefsClient> {
  const { baseUrl, token } = await connection();
  return createClient<paths>({
    baseUrl,
    headers: { Authorization: `Bearer ${token}` },
    fetch: pluginFetch,
  });
}

/** What a generated client call resolves to: the data, or the error body of a refusal. */
type Sent<Data> =
  | { readonly data: Data; readonly error?: never; readonly response: Response }
  | { readonly data?: never; readonly error: unknown; readonly response: Response };

/** The reply of a generated client call, or the `ServerFailure` its status names. */
export async function replyOf<Data>(sent: Promise<Sent<Data>>): Promise<Data> {
  const reply = await sent;
  // openapi-fetch sets `error` on every refused reply, a refused 204 included.
  if (!("error" in reply) && reply.response.ok) return reply.data;
  throw failureOf(reply.response.status, "error" in reply ? reply.error : undefined);
}

/** Sends one request with the device token and returns the reply once its status is known. */
async function request(
  method: Method,
  path: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<Response> {
  const { baseUrl, token } = await connection();
  const headers: Record<string, string> = { Authorization: `Bearer ${token}` };
  const init: RequestInit = { method, headers };
  if (signal !== undefined) init.signal = signal;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  const response = await pluginFetch(new Request(`${baseUrl}${path}`, init));
  if (!response.ok) {
    throw failureOf(response.status, await response.json().catch(() => null));
  }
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

export async function read<T>(
  path: string,
  schema: z.ZodType<T>,
  signal?: AbortSignal,
): Promise<T> {
  return parse(schema, await send("GET", path, undefined, signal));
}

export async function act(
  method: Method,
  path: string,
  body?: unknown,
  signal?: AbortSignal,
): Promise<null> {
  await send(method, path, body, signal);
  return null;
}
