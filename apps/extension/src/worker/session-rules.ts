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
  type Session,
  type SessionBook,
  type SessionRefusal,
  isRefusedRecording,
  withSession,
} from "./session-book";
import { schedulePendingEnds } from "./pending-ends";
import { onPendingDue, onTabClosed, onTabGone, onTabsMissing, onUnloading } from "./session-page";
import {
  desktopResume,
  desktopStop,
  onRefused,
  onResumeRecording,
  onStop,
  onStopEvery,
} from "./session-recording";

export type SessionInput =
  | { readonly kind: "tab_message"; readonly tabId: number; readonly message: TabToWorker }
  // Stamped in the listener, so time spent queued on the serial chain does not count.
  | { readonly kind: "tab_gone"; readonly tabId: number; readonly atMs: number }
  | { readonly kind: "tab_closed"; readonly tabId: number; readonly atMs: number }
  | { readonly kind: "pending_due" }
  | { readonly kind: "tabs_missing"; readonly tabIds: readonly number[] }
  /** The popup's Stop or the shortcut's, stamped at the press like `tab_gone`. */
  | { readonly kind: "stop"; readonly tabId: number; readonly pressedAtMs: number }
  /** The shortcut pressed away from a Meet call stops every session that records. */
  | { readonly kind: "stop_every" }
  | { readonly kind: "stop_session"; readonly sessionId: string; readonly requestId: number }
  | { readonly kind: "resume_session"; readonly sessionId: string; readonly requestId: number }
  | { readonly kind: "resume_recording"; readonly tabId: number }
  /** The host answered an event of the session `rejected` with reason `declined` or `unjudged`. */
  | { readonly kind: "refused"; readonly sessionId: string; readonly refusal: SessionRefusal };

export interface Decision {
  /** The input book itself when nothing changed, so the caller skips the write. */
  readonly book: SessionBook;
  readonly queued: readonly QueuedEvent[];
  readonly effects: readonly Effect[];
}

/**
 * Kept events of a session the worker already ended (a reload after the resume window) are sent
 * as late lines after the worker's own end. The server rejoins them to the call, settles the end
 * with them or files them, by their capture time.
 */
function onLateEvent(
  outcome: Outcome,
  tabId: number,
  message: Extract<TabToWorker, { type: "event" }>,
  known: Extract<Session, { phase: "ended" }>,
) {
  const sessionId = message.session_id;
  const stored: Effect = { kind: "stored", tabId, sessionId, n: message.n };
  if (known.lastTabN >= message.n) {
    outcome.effects.push(stored);
    return;
  }
  const seq = known.lastSeq + 1;
  outcome.book = withSession(outcome.book, sessionId, {
    ...known,
    lastSeq: seq,
    lastTabN: message.n,
  });
  queueEvent(outcome, sessionId, seq, message.event);
  outcome.effects.push(stored, { kind: "session_ended", tabId, sessionId });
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
    onLateEvent(outcome, tabId, message, known);
    return;
  }
  if (known && known.lastSeq >= message.n) {
    outcome.effects.push(stored);
    return;
  }
  // The host refuses every event of a refused session, so the worker keeps them from it. Only the
  // end goes: the host's answer to it lets the idle worker close the native port. The tab drops
  // what it held when it heard of the refusal, so a gap in its numbers is no fault.
  const isSessionRefused = known !== undefined && isRefusedRecording(known.recording);
  const expectedSeq = (known?.lastSeq ?? 0) + 1;
  if (message.n > expectedSeq && !isSessionRefused) {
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
    outcome.book = withSession(outcome.book, sessionId, ended);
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
  if (!isSessionRefused || event.kind === "call_ended")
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
  const wasAway = known?.phase === "away";
  attachTab(outcome, tabId, sessionId, nowMs);
  schedulePendingEnds(outcome, nowMs);
  const attached = outcome.book.sessions[sessionId];
  if (attached?.phase !== "attached") return;
  const recording = attached.recording;
  switch (recording.kind) {
    // The desktop resumed the session while the page was away: the tab says so as it records.
    case "resuming":
      outcome.book = withSession(outcome.book, sessionId, {
        ...attached,
        recording: { kind: "capturing" },
      });
      outcome.effects.push({
        kind: "recording_changed",
        tabId,
        sessionId,
        capture: "capturing",
        atMs: nowMs,
      });
      return;
    // A Stop that came while the page was away wrote no line: the fresh tab starts as capturing,
    // so it writes the line with the time of the press, and the host stops the call's audio from
    // then. A tab that stayed attached already wrote it.
    case "stopped":
      if (wasAway) {
        outcome.effects.push({
          kind: "recording_changed",
          tabId,
          sessionId,
          capture: "stopped",
          atMs: recording.stoppedAtMs,
        });
      } else {
        outcome.effects.push({ kind: "recording_state", tabId, sessionId, capture: "stopped" });
      }
      return;
    case "capturing":
    case "declined":
    case "unjudged":
      outcome.effects.push({ kind: "recording_state", tabId, sessionId, capture: recording.kind });
      return;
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
      onStop(outcome, input.tabId, input.pressedAtMs);
      return;
    case "stop_every":
      onStopEvery(outcome, nowMs);
      return;
    case "stop_session":
      desktopStop(outcome, input.sessionId, input.requestId, nowMs);
      return;
    case "resume_session":
      desktopResume(outcome, input.sessionId, input.requestId, nowMs);
      return;
    case "resume_recording":
      onResumeRecording(outcome, input.tabId, nowMs);
      return;
    case "refused":
      onRefused(outcome, input.sessionId, input.refusal, nowMs);
      return;
  }
}

/** The lifecycle's step. */
export function decide(book: SessionBook, input: SessionInput, nowMs: number): Decision {
  const outcome: Outcome = { start: book, book, queued: [], effects: [] };
  apply(outcome, input, nowMs);
  outcome.book = pruneEnded(outcome.book, nowMs);
  return { book: outcome.book, queued: outcome.queued, effects: outcome.effects };
}
