// The worker's session lifecycle. Pure: no chrome.*, no clock. background.ts reads the state,
// calls `decide`, writes the next state and the queued event messages in one storage write, and
// then runs the effects.
//
// A session is one call in one tab. Its events carry seq = the content script's event number n,
// so seq runs 1, 2, 3 ... per session and survives a worker restart. An event the worker makes
// itself (a call_ended) takes the next seq, and the session is ended from then on: a later tab
// event with a new `n` is queued after that end at the next seq, so no seq is ever used twice.
import type { TabToWorker } from "../shared/tab-messages";
import {
  attachTab,
  type Effect,
  type Outcome,
  pruneEnded,
  type QueuedEvent,
  queueEvent,
  schedulePendingEnds,
  type Session,
  type SessionBook,
  withSession,
} from "./session-book";
import { onPendingDue, onTabClosed, onTabGone, onTabsMissing, onUnloading } from "./session-page";
import {
  desktopPaused,
  desktopResumed,
  desktopStop,
  onResumeRecording,
  onStop,
  onTitleDelivered,
} from "./session-recording";

export type SessionInput =
  | { readonly kind: "tab_message"; readonly tabId: number; readonly message: TabToWorker }
  // Stamped in the listener, so time spent queued on the serial chain does not count.
  | { readonly kind: "tab_gone"; readonly tabId: number; readonly atMs: number }
  | { readonly kind: "tab_closed"; readonly tabId: number; readonly atMs: number }
  | { readonly kind: "pending_due" }
  | { readonly kind: "tabs_missing"; readonly tabIds: readonly number[] }
  | { readonly kind: "stop"; readonly tabId: number }
  | { readonly kind: "stop_session"; readonly sessionId: string; readonly requestId: number }
  | { readonly kind: "desktop_paused"; readonly sessionId: string }
  | { readonly kind: "desktop_resumed"; readonly sessionId: string }
  | { readonly kind: "resume_recording"; readonly tabId: number }
  | {
      readonly kind: "title_delivered";
      readonly sessionId: string;
      readonly verdict: "acked" | "refused";
    };

export interface Decision {
  /** The input book itself when nothing changed, so the caller skips the write. */
  readonly book: SessionBook;
  readonly queued: readonly QueuedEvent[];
  readonly effects: readonly Effect[];
}

function onEvent(
  outcome: Outcome,
  tabId: number,
  message: Extract<TabToWorker, { type: "event" }>,
  nowMs: number,
) {
  const sessionId = message.session_id;
  const stored: Effect = { kind: "stored", tabId, sessionId, n: message.n };
  const known = outcome.book.sessions[sessionId];
  if (known?.phase === "ended") {
    if (known.lastTabN >= message.n) {
      outcome.effects.push(stored);
      return;
    }
    // Kept events of a session the worker already ended (a reload after the resume window) are
    // sent as late lines after the worker's own end. The server rejoins them to the call, settles
    // the end with them or files them, by their capture time.
    const seq = known.lastSeq + 1;
    outcome.book = withSession(outcome.book, sessionId, {
      ...known,
      lastSeq: seq,
      lastTabN: message.n,
    });
    queueEvent(outcome, sessionId, seq, message.event);
    outcome.effects.push(stored, { kind: "session_ended", tabId, sessionId });
    return;
  }
  if (known && known.lastSeq >= message.n) {
    outcome.effects.push(stored);
    return;
  }
  const expectedSeq = (known?.lastSeq ?? 0) + 1;
  if (message.n > expectedSeq) {
    outcome.effects.push({ kind: "fault", fault: "seq_gap", sessionId, seq: expectedSeq });
  }
  let event = message.event;
  if (event.kind === "call_started") event = { ...event, tab_id: tabId };
  if (known?.phase !== "attached" || known.tabId !== tabId)
    attachTab(outcome, tabId, sessionId, nowMs);
  if (event.kind === "call_ended") {
    const ended: Session = {
      phase: "ended",
      lastSeq: message.n,
      lastTabN: message.n,
      endedAtMs: nowMs,
    };
    outcome.book = pruneEnded(withSession(outcome.book, sessionId, ended));
    outcome.effects.push({ kind: "set_discardable", tabId, isDiscardable: true });
  } else {
    const current = outcome.book.sessions[sessionId];
    if (current?.phase === "attached") {
      outcome.book = withSession(outcome.book, sessionId, {
        ...current,
        lastSeq: message.n,
        lastHeardAtMs: nowMs,
      });
    }
  }
  queueEvent(outcome, sessionId, message.n, event);
  schedulePendingEnds(outcome, nowMs);
  outcome.effects.push(stored);
}

function onResume(outcome: Outcome, tabId: number, sessionId: string, nowMs: number) {
  const known = outcome.book.sessions[sessionId];
  // The worker already ended this session: the page came back too late.
  if (known?.phase === "ended") {
    outcome.effects.push({ kind: "session_ended", tabId, sessionId });
    return;
  }
  attachTab(outcome, tabId, sessionId, nowMs);
  schedulePendingEnds(outcome, nowMs);
  const attached = outcome.book.sessions[sessionId];
  if (attached?.phase === "attached") {
    const capture = attached.recording.kind;
    const title = attached.title;
    outcome.effects.push({ kind: "recording_state", tabId, sessionId, capture, title });
  }
}

function apply(outcome: Outcome, input: SessionInput, nowMs: number): void {
  switch (input.kind) {
    case "tab_message":
      if (input.message.type === "event") onEvent(outcome, input.tabId, input.message, nowMs);
      else if (input.message.type === "resume")
        onResume(outcome, input.tabId, input.message.session_id, nowMs);
      else if (input.message.type === "unloading")
        onUnloading(outcome, input.tabId, input.message.session_id, input.message.call_seen_at_ms);
      return;
    case "tab_gone":
      onTabGone(outcome, input.tabId, input.atMs);
      return;
    case "tab_closed":
      onTabClosed(outcome, input.tabId, input.atMs);
      return;
    case "pending_due":
      onPendingDue(outcome, nowMs);
      return;
    case "tabs_missing":
      onTabsMissing(outcome, input.tabIds, nowMs);
      return;
    case "stop":
      onStop(outcome, input.tabId, nowMs);
      return;
    case "stop_session":
      desktopStop(outcome, input.sessionId, input.requestId, nowMs);
      return;
    case "desktop_paused":
      desktopPaused(outcome, input.sessionId);
      return;
    case "desktop_resumed":
      desktopResumed(outcome, input.sessionId);
      return;
    case "resume_recording":
      onResumeRecording(outcome, input.tabId, nowMs);
      return;
    case "title_delivered":
      onTitleDelivered(outcome, input.sessionId, input.verdict);
      return;
  }
}

/** The lifecycle's step. */
export function decide(book: SessionBook, input: SessionInput, nowMs: number): Decision {
  const outcome: Outcome = { start: book, book, queued: [], effects: [] };
  apply(outcome, input, nowMs);
  return { book: outcome.book, queued: outcome.queued, effects: outcome.effects };
}
