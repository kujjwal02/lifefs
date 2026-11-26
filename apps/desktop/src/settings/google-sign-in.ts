// The app's side of a Google sign-in. The server runs the sign-in itself (the PKCE loopback
// flow) and the app only starts it, opens Google's page and polls. So the stage is derived on
// each render from the start request and the last poll reply, never stored.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { commands } from "../gen/bindings";
import { failureMessage, ServerFailure } from "../server/api";
import { rereadGoogleViews } from "../server/google-queries";
import { useServerApi } from "../server/queries";
import type { GoogleUse, RefusalReason, SignInState, StartedSignIn } from "../server/schema";

/** Fast enough that the account shows soon after Google's page closes. */
const POLL_MS = 1_500;

/** Who a sign-in is for: a new account, or a listed one that signs in again. */
export type SignInTarget =
  | { readonly kind: "new" }
  | { readonly kind: "account"; readonly email: string };

export interface SignInRequest {
  readonly target: SignInTarget;
  readonly uses: readonly GoogleUse[];
}

/** Every use, for a new account: one consent asks for Calendar and Drive together. */
export const allUses: readonly GoogleUse[] = ["calendar", "drive_playback"];

export type SignInStage =
  | { readonly stage: "idle" }
  | { readonly stage: "starting" }
  | { readonly stage: "start_failed"; readonly message: string }
  | { readonly stage: "waiting" }
  | { readonly stage: "signed_in"; readonly email: string }
  | { readonly stage: "refused"; readonly reason: RefusalReason }
  | { readonly stage: "expired" }
  /** Another sign-in started after this one, so the server stopped waiting for it. */
  | { readonly stage: "superseded" }
  | { readonly stage: "unread"; readonly message: string };

type Start =
  | { readonly status: "idle" }
  | { readonly status: "pending" }
  | { readonly status: "error"; readonly error: unknown }
  | { readonly status: "success" };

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
  switch (poll.status) {
    case "pending":
      return { stage: "waiting" };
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
      return { stage: "waiting" };
    case "signed_in":
      return { stage: "signed_in", email: reply.email };
    case "refused":
      return { stage: "refused", reason: reply.reason };
    case "expired":
      return { stage: "expired" };
  }
}

function pollOf(
  status: "pending" | "error" | "success",
  reply: SignInState | undefined,
  error: unknown,
): Poll {
  if (reply !== undefined) return { status: "success", reply };
  return status === "error" ? { status: "error", error } : { status: "pending" };
}

function startOf(status: "idle" | "pending" | "error" | "success", error: unknown): Start {
  return status === "error" ? { status, error } : { status };
}

/** Outside the app there is no browser to open; the mock flow goes on without it. */
function openConsent(started: StartedSignIn): Promise<null> {
  return isTauri() ? commands.openGoogleConsent(started.consent_url) : Promise.resolve(null);
}

/** One sign-in at a time: the server stops waiting for an open one when another starts. */
export function useGoogleSignIn() {
  const api = useServerApi();
  const client = useQueryClient();
  const open = useMutation({ mutationFn: openConsent });
  const start = useMutation({
    mutationFn: (request: SignInRequest) =>
      api.startSignIn({
        uses: request.uses,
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
    refetchInterval: (query) => (query.state.data?.state === "waiting" ? POLL_MS : false),
  });
  const stage = signInStage(
    startOf(start.status, start.error),
    pollOf(poll.status, poll.data, poll.error),
  );
  const isSignedIn = stage.stage === "signed_in";
  useEffect(() => {
    if (isSignedIn) rereadGoogleViews(client);
  }, [isSignedIn, client]);
  return {
    stage,
    /** The last request, so a row knows the sign-in is its own and Try again repeats it. */
    request: start.variables ?? null,
    begin: (request: SignInRequest) => {
      open.reset();
      start.mutate(request);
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
