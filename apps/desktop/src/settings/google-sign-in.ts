// The app's side of a Google sign-in. The server runs the sign-in itself (the PKCE loopback
// flow) and the app only starts it, opens Google's page and polls. So the stage is derived on
// each render from the start request and the last poll reply, never stored.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { commands, type ServerInUse } from "../gen/bindings";
import { failureMessage, ServerFailure } from "../server/api";
import { rereadGoogleViews } from "../server/google-queries";
import { useServerApi } from "../server/queries";
import { useServerChoice } from "./server-choice-query";
import type { GoogleUse, RefusalReason, SignInState, StartedSignIn } from "../server/schema";

const loopbackHosts = new Set(["127.0.0.1", "localhost", "[::1]"]);

/** Whether this app can finish a sign-in on the server in use. */
export type CanSignIn =
  | { readonly kind: "yes" }
  | { readonly kind: "server_elsewhere"; readonly reason: string };

const serverElsewhere: CanSignIn = {
  kind: "server_elsewhere",
  reason:
    "This server runs on another machine, and Google returns each sign-in to that machine. Sign in there with lifefs sources sign-in, or use the server on this Mac.",
};

/**
 * Google sends the browser back to the server's own machine, so a server on another machine
 * cannot finish a sign-in started here. A remote choice always counts as another machine, even
 * through a loopback tunnel.
 */
function canSignInOn(server: ServerInUse | undefined): CanSignIn {
  if (server === undefined) return { kind: "yes" };
  switch (server.kind) {
    case "own":
      return { kind: "yes" };
    case "remote":
      return serverElsewhere;
    case "environment":
      return URL.canParse(server.base_url) && loopbackHosts.has(new URL(server.base_url).hostname)
        ? { kind: "yes" }
        : serverElsewhere;
  }
}

/** Fast enough that the account shows soon after Google's page closes. */
const POLL_MS = 1_500;

/** Who a sign-in is for: a new account, or a listed one that signs in again. */
export type SignInTarget =
  | { readonly kind: "new" }
  | { readonly kind: "account"; readonly email: string };

export interface SignInRequest {
  readonly target: SignInTarget;
  /** Uses whose permission the sign-in asks for without switching the use on. */
  readonly scopesOnly: readonly GoogleUse[];
  readonly uses: readonly GoogleUse[];
}

/** Every use, for a new account: one consent asks for Calendar and Drive together. */
export const allUses: readonly GoogleUse[] = ["calendar", "drive_playback"];

export type SignInStage =
  | { readonly stage: "idle" }
  | { readonly stage: "starting" }
  | { readonly stage: "start_failed"; readonly message: string }
  /** `expiresAt` is when the server stops waiting for Google's page, in UTC. */
  | { readonly stage: "waiting"; readonly expiresAt: string }
  | { readonly stage: "signed_in"; readonly email: string }
  | { readonly stage: "refused"; readonly reason: RefusalReason }
  | { readonly stage: "expired" }
  /** The server answers 404: another sign-in replaced this one, or the server restarted. */
  | { readonly stage: "superseded" }
  | { readonly stage: "unread"; readonly message: string };

type Start =
  | { readonly status: "idle" }
  | { readonly status: "pending" }
  | { readonly status: "error"; readonly error: unknown }
  | { readonly status: "success"; readonly expiresAt: string };

type Poll =
  | { readonly status: "pending" }
  | { readonly status: "error"; readonly error: unknown }
  | { readonly status: "success"; readonly reply: SignInState };

/** The stage of a sign-in, from where its start and its last poll stand. */
function signInStage(start: Start, poll: Poll): SignInStage {
  switch (start.status) {
    case "idle":
      return { stage: "idle" };
    case "pending":
      return { stage: "starting" };
    case "error":
      return { stage: "start_failed", message: failureMessage(start.error) };
    case "success":
      break;
  }
  const { expiresAt } = start;
  switch (poll.status) {
    case "pending":
      return { stage: "waiting", expiresAt };
    case "error":
      return poll.error instanceof ServerFailure && poll.error.kind === "not_found"
        ? { stage: "superseded" }
        : { stage: "unread", message: failureMessage(poll.error) };
    case "success":
      break;
  }
  const { reply } = poll;
  switch (reply.state) {
    case "waiting":
      return { stage: "waiting", expiresAt };
    case "signed_in":
      return { stage: "signed_in", email: reply.email };
    case "refused":
      return { stage: "refused", reason: reply.reason };
    case "expired":
      return { stage: "expired" };
  }
}

/**
 * Whether a failed poll ends the sign-in. A 404 means the server dropped it, and a first poll that
 * fails has nothing to show. Any other failure after a reply is a blip: the last reply stands and
 * the next poll retries.
 */
function isPollLost(hasReply: boolean, error: unknown): boolean {
  return !hasReply || (error instanceof ServerFailure && error.kind === "not_found");
}

function pollOf(
  status: "pending" | "error" | "success",
  reply: SignInState | undefined,
  error: unknown,
): Poll {
  if (status === "error" && isPollLost(reply !== undefined, error)) {
    return { status: "error", error };
  }
  if (reply !== undefined) return { status: "success", reply };
  return { status: "pending" };
}

function startOf(
  status: "idle" | "pending" | "error" | "success",
  error: unknown,
  started: StartedSignIn | undefined,
): Start {
  if (status === "error") return { status, error };
  if (status === "success" && started !== undefined) {
    return { status, expiresAt: started.expires_at };
  }
  return { status: status === "success" ? "pending" : status };
}

/** Outside the app there is no browser to open; the mock flow goes on without it. */
function openConsent(started: StartedSignIn): Promise<null> {
  return isTauri() ? commands.openGoogleConsent(started.consent_url) : Promise.resolve(null);
}

/** One sign-in at a time: the server stops waiting for an open one when another starts. */
export function useGoogleSignIn() {
  const api = useServerApi();
  const client = useQueryClient();
  const canSignIn = canSignInOn(useServerChoice().data?.in_use);
  const open = useMutation({ mutationFn: openConsent });
  const start = useMutation({
    mutationFn: (request: SignInRequest) =>
      api.startSignIn({
        uses: request.uses,
        scopesOnly: request.scopesOnly,
        loginHint: request.target.kind === "account" ? request.target.email : null,
      }),
    onSuccess: (started) => {
      open.mutate(started);
    },
  });
  const signInId = start.data?.sign_in_id ?? null;
  const poll = useQuery({
    queryKey: ["google", "sign-in", signInId],
    queryFn: ({ signal }) =>
      signInId === null
        ? Promise.reject(new Error("no sign-in started"))
        : api.signInState({ signInId }, signal),
    enabled: signInId !== null,
    retry: false,
    gcTime: 0,
    // The poll is bounded by the server's expiry, and the sign-in finishes in another window, so
    // an occluded Settings window must keep polling.
    refetchIntervalInBackground: true,
    refetchInterval: (query) => {
      const { data, status, error } = query.state;
      if (status === "error" && isPollLost(data !== undefined, error)) return false;
      return data?.state === "waiting" ? POLL_MS : false;
    },
  });
  const stage = signInStage(
    startOf(start.status, start.error, start.data),
    pollOf(poll.status, poll.data, poll.error),
  );
  const isSignedIn = stage.stage === "signed_in";
  useEffect(() => {
    if (isSignedIn) rereadGoogleViews(client);
  }, [isSignedIn, client]);
  return {
    stage,
    canSignIn,
    /** The last request, so a row knows the sign-in is its own and Try again repeats it. */
    request: start.variables ?? null,
    begin: (request: SignInRequest) => {
      open.reset();
      start.mutate(request);
    },
    /** Drops the sign-in from view. The server's waiter ends on its own or when the next one starts. */
    cancel: () => {
      open.reset();
      start.reset();
    },
    /** Opens Google's page again, for a browser tab the user closed while the server waits. */
    reopen: () => {
      if (start.data !== undefined) open.mutate(start.data);
    },
    openErrorMessage: open.isError ? failureMessage(open.error) : null,
  };
}

export type GoogleSignIn = ReturnType<typeof useGoogleSignIn>;

/** Whether the shown sign-in belongs to `target`. */
export function isSignInFor(signIn: GoogleSignIn, target: SignInTarget): boolean {
  const shown = signIn.request?.target;
  if (shown === undefined) return false;
  switch (target.kind) {
    case "new":
      return shown.kind === "new";
    case "account":
      return shown.kind === "account" && shown.email.toLowerCase() === target.email.toLowerCase();
  }
}
