// The ticket behind a streamed recording's URL. It is renewed before it expires, so the URL and
// the element playing it stay put; only a ticket that expired first brings a new URL.
import { useEffect, useReducer } from "react";
import { failureMessage } from "../../server/api";
import type { LibraryApi } from "../client/api";
import { useStreamTicketApi } from "../client/queries";
import type {
  DriveStreamFailure,
  StreamTarget,
  StreamTicket,
  StreamTicketRenewal,
} from "../client/schema";

type TicketState =
  | { readonly kind: "asking" }
  | {
      readonly kind: "ready";
      readonly ticket: string;
      readonly url: string;
      /** UTC RFC 3339. */
      readonly expiresAt: string;
    }
  | { readonly kind: "unavailable"; readonly failure: DriveStreamFailure }
  /** The server did not answer the ask; the message says why. */
  | { readonly kind: "failed"; readonly message: string };

type TicketEvent =
  | { readonly kind: "answered"; readonly answer: StreamTicket }
  | { readonly kind: "renewed"; readonly expiresAt: string }
  | { readonly kind: "not_answered"; readonly message: string };

function answeredState(answer: StreamTicket): TicketState {
  switch (answer.kind) {
    case "granted": {
      const { ticket, url, expiresAt } = answer;
      return { kind: "ready", ticket, url, expiresAt };
    }
    case "unavailable":
      return { kind: "unavailable", failure: answer.failure };
  }
}

function stepTicket(state: TicketState, event: TicketEvent): TicketState {
  switch (event.kind) {
    case "answered":
      return answeredState(event.answer);
    // A renewal is sent only for a ready ticket, so it changes nothing else.
    case "renewed":
      return state.kind === "ready" ? { ...state, expiresAt: event.expiresAt } : state;
    case "not_answered":
      return { kind: "failed", message: event.message };
  }
}

type TicketOps = Pick<LibraryApi, "streamTicket" | "renewStreamTicket">;

const asking: TicketState = { kind: "asking" };

/** Renewing two minutes early leaves room for a slow reply before the ten minutes end. */
const RENEW_BEFORE_EXPIRY_MS = 2 * 60 * 1000;
/** A server clock ahead of this Mac's would make every ticket look due; this floor stops a loop. */
const MIN_RENEW_GAP_MS = 30 * 1000;

async function askedTicket(
  ops: TicketOps,
  target: StreamTarget,
  signal: AbortSignal,
): Promise<TicketEvent> {
  try {
    return { kind: "answered", answer: await ops.streamTicket(target, signal) };
  } catch (error) {
    return { kind: "not_answered", message: failureMessage(error) };
  }
}

async function renewedTicket(
  ops: TicketOps,
  target: StreamTarget,
  ticket: string,
  signal: AbortSignal,
): Promise<TicketEvent> {
  // A failed renewal is not reported: a new ticket replaces it, and a failed ask is reported.
  const renewal = await ops
    .renewStreamTicket({ ...target, ticket }, signal)
    .catch((): StreamTicketRenewal => ({ kind: "gone" }));
  switch (renewal.kind) {
    case "renewed":
      return { kind: "renewed", expiresAt: renewal.expiresAt };
    case "gone":
      return askedTicket(ops, target, signal);
  }
}

function renewDelayMs(expiresAt: string): number {
  const untilExpiryMs = Date.parse(expiresAt) - Date.now();
  if (Number.isNaN(untilExpiryMs)) return MIN_RENEW_GAP_MS;
  return Math.max(MIN_RENEW_GAP_MS, untilExpiryMs - RENEW_BEFORE_EXPIRY_MS);
}

/** The ticket for one file. Key the caller by the target: a new file starts at `asking`. */
export function useStreamTicket(target: StreamTarget): TicketState {
  const ops = useStreamTicketApi();
  const [state, dispatch] = useReducer(stepTicket, asking);
  const { meetingId, relativePath } = target;
  useEffect(() => {
    const aborted = new AbortController();
    void askedTicket(ops, { meetingId, relativePath }, aborted.signal).then((event) => {
      if (!aborted.signal.aborted) dispatch(event);
    });
    return () => {
      aborted.abort();
    };
  }, [ops, meetingId, relativePath]);
  useEffect(() => {
    if (state.kind !== "ready") return;
    const aborted = new AbortController();
    const timer = setTimeout(() => {
      const renewal = renewedTicket(ops, { meetingId, relativePath }, state.ticket, aborted.signal);
      void renewal.then((event) => {
        if (!aborted.signal.aborted) dispatch(event);
      });
    }, renewDelayMs(state.expiresAt));
    return () => {
      clearTimeout(timer);
      aborted.abort();
    };
  }, [ops, meetingId, relativePath, state]);
  return state;
}
