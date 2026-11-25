// How the desktop reaches the real server: through the Tauri HTTP plugin, so the loopback call
// needs no CORS. The base URL and device token come from the Rust side, asked once per request,
// so a token reread from the token file by Reconnect applies at once.
import { type ApiError, createLifefsClient, type LifefsClient } from "@lifefs/api-client";
import { isTauri } from "@tauri-apps/api/core";
import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import { z } from "zod";
import { commands } from "../gen/bindings";
import { ServerFailure } from "./api";

interface Connection {
  readonly baseUrl: string;
  readonly token: string;
}

async function connection(): Promise<Connection> {
  // A dev page opened in a plain browser has no Rust side to ask; `?scenario=` gives it the mock.
  if (!isTauri()) {
    throw new ServerFailure(
      "outside_app",
      "This window reaches the server only inside the lifefs app. Open it from the lifefs menu.",
    );
  }
  const known = await commands.serverConnection();
  switch (known.status) {
    case "no_token":
      throw new ServerFailure(
        "no_token",
        `This Mac has no device token at ${known.path}. Quit and reopen lifefs, and its server issues one. With a separate server, write the token there, then choose Reconnect to server in the lifefs menu.`,
      );
    case "token_file_exposed":
      throw new ServerFailure(
        "token_file_exposed",
        `The device token file is readable by other users or owned by another user. Quit and reopen lifefs, and its server replaces it. With a separate server, make it yours with mode 600: chmod 600 ${known.path}, then choose Reconnect to server in the lifefs menu.`,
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

/** The generated client, with this Mac's token. Make one per request. */
export async function lifefsClient(): Promise<LifefsClient> {
  const { baseUrl, token } = await connection();
  return createLifefsClient(baseUrl, token, pluginFetch);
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
