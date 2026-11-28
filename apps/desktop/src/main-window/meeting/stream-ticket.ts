// The lifecycle of one streamed file: the ticket behind its URL, renewed before it expires so the
// URL and the element stay put, and one new ticket when the element fails on a live one. A server
// restart, a Mac asleep past the ticket's ten minutes, an evicted ticket and a Drive read cut
// mid-body all show only as an element error, and a new ticket clears each of them. Once the new
// element loads media the stream works again, so a later failure, such as a second sleep, gets
// its own new ticket.
import { useEffect, useReducer } from "react";
import { failureMessage } from "../../server/api";
import { reportFailure } from "../../shell/webview-failure";
import type { LibraryApi } from "../client/api";
import { useStreamTicketApi } from "../client/queries";
import type { StreamFailure, StreamTarget, StreamTicket } from "../client/schema";
import type { ElementOutcome } from "./recording-video";

/**
 * Whether the element failed and got a new ticket that has not loaded media yet. A failure in
 * that window means the new ticket did not help, so the stream stops instead of asking again.
 */
type Recovery = "unused" | "used";

export type StreamState =
  | { readonly kind: "asking"; readonly recovery: Recovery }
  | {
      readonly kind: "ready";
      readonly ticket: string;
      readonly url: string;
      /** UTC RFC 3339. */
      readonly expiresAt: string;
      readonly recovery: Recovery;
    }
  | { readonly kind: "unavailable"; readonly failure: StreamFailure }
  /** The server did not answer the ask; the message says why. */
  | { readonly kind: "failed"; readonly message: string }
  /** The element failed again on its new ticket. */
  | { readonly kind: "stopped" };

type StreamEvent =
  | { readonly kind: "answered"; readonly answer: StreamTicket }
  | { readonly kind: "renewed"; readonly expiresAt: string }
  /** The renewal found no ticket, or failed: ask a new one. */
  | { readonly kind: "ticket_lost" }
  | { readonly kind: "not_answered"; readonly message: string }
  /** The `<video>` could not load or go on with the stream. */
  | { readonly kind: "element_failed" }
  /** The `<video>` loaded media from the ticket's URL, so the ticket works. */
  | { readonly kind: "media_loaded" };

function answeredState(answer: StreamTicket, recovery: Recovery): StreamState {
  switch (answer.kind) {
    case "granted": {
      const { ticket, url, expiresAt } = answer;
      return { kind: "ready", ticket, url, expiresAt, recovery };
    }
    case "unavailable":
      return { kind: "unavailable", failure: answer.failure };
  }
}

/** Each event moves one state only; any other state stays as it is. */
function stepStream(state: StreamState, event: StreamEvent): StreamState {
  switch (event.kind) {
    case "answered":
      return state.kind === "asking" ? answeredState(event.answer, state.recovery) : state;
    case "renewed":
      return state.kind === "ready" ? { ...state, expiresAt: event.expiresAt } : state;
    case "ticket_lost":
      return state.kind === "ready" ? { kind: "asking", recovery: state.recovery } : state;
    case "not_answered":
      return state.kind === "asking" ? { kind: "failed", message: event.message } : state;
    case "element_failed":
      return state.kind === "ready" ? afterElementFailed(state.recovery) : state;
    // An unchanged state is the same object, so React skips the render.
    case "media_loaded":
      return state.kind === "ready" && state.recovery === "used"
        ? { ...state, recovery: "unused" }
        : state;
  }
}

function afterElementFailed(recovery: Recovery): StreamState {
  switch (recovery) {
    case "unused":
      return { kind: "asking", recovery: "used" };
    case "used":
      return { kind: "stopped" };
  }
}

type TicketOps = Pick<LibraryApi, "streamTicket" | "renewStreamTicket">;

const firstAsk: StreamState = { kind: "asking", recovery: "unused" };

/** Renewing two minutes early leaves room for a slow reply before the ten minutes end. */
const RENEW_BEFORE_EXPIRY_MS = 2 * 60 * 1000;
/** A server clock ahead of this Mac's would make every ticket look due; this floor stops a loop. */
const MIN_RENEW_GAP_MS = 30 * 1000;

async function askedTicket(
  ops: TicketOps,
  target: StreamTarget,
  signal: AbortSignal,
): Promise<StreamEvent> {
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
): Promise<StreamEvent> {
  try {
    const renewal = await ops.renewStreamTicket({ ...target, ticket }, signal);
    switch (renewal.kind) {
      case "renewed":
        return { kind: "renewed", expiresAt: renewal.expiresAt };
      case "gone":
        return { kind: "ticket_lost" };
    }
  } catch {
    // A refused or unanswered renewal is no 404: the log keeps it, then a new ask replaces it.
    if (!signal.aborted) reportFailure("stream_renewal_failed");
    return { kind: "ticket_lost" };
  }
}

function renewDelayMs(expiresAt: string): number {
  const untilExpiryMs = Date.parse(expiresAt) - Date.now();
  if (Number.isNaN(untilExpiryMs)) return MIN_RENEW_GAP_MS;
  return Math.max(MIN_RENEW_GAP_MS, untilExpiryMs - RENEW_BEFORE_EXPIRY_MS);
}

/** Logs a state the owner sees as the Drive notice, so a live run can tell the causes apart. */
function reportEntered(state: StreamState) {
  switch (state.kind) {
    case "unavailable":
    case "failed":
      reportFailure("stream_unavailable");
      return;
    case "stopped":
      reportFailure("stream_stopped");
      return;
    case "asking":
    case "ready":
      return;
  }
}

/**
 * The stream of one file, and the call that tells it how the element fared. Key the caller by
 * the target: a new file starts at a first ask.
 */
export function useStream(
  target: StreamTarget,
): readonly [StreamState, (outcome: ElementOutcome) => void] {
  const ops = useStreamTicketApi();
  const [state, dispatch] = useReducer(stepStream, firstAsk);
  const { meetingId, relativePath } = target;
  useEffect(() => {
    reportEntered(state);
  }, [state]);
  useEffect(() => {
    if (state.kind !== "asking") return;
    const aborted = new AbortController();
    void askedTicket(ops, { meetingId, relativePath }, aborted.signal).then((event) => {
      if (!aborted.signal.aborted) dispatch(event);
    });
    return () => {
      aborted.abort();
    };
  }, [ops, meetingId, relativePath, state]);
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
  return [
    state,
    (outcome) => {
      switch (outcome) {
        case "loaded":
          dispatch({ kind: "media_loaded" });
          return;
        case "failed":
          dispatch({ kind: "element_failed" });
          return;
      }
    },
  ];
}
