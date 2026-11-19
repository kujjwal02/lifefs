// The worker's session lifecycle. Pure: no chrome.*, no clock. background.ts reads the state,
// calls `decide`, writes the next state and the queued event messages in one storage write, and
// then runs the effects.
//
// A session is one call in one tab. Its events carry seq = the content script's event number n,
// so seq runs 1, 2, 3 ... per session and survives a worker restart. An event the worker makes
// itself (a call_ended) takes the next seq, and the session is ended from then on: a later tab
// event with a new `n` is queued after that end at the next seq, so no seq is ever used twice.
import { CLOSE_ORDER_WINDOW_MS, RESUME_WINDOW_MS } from "../shared/names";
import type { TabToWorker } from "../shared/tab-messages";
import {
  attachTab,
  type Effect,
  endSession,
  type Outcome,
  pruneEnded,
  type QueuedEvent,
  queueEvent,
  schedulePendingEnds,
  type Session,
  type SessionBook,
  sessionOfTab,
  withSession,
} from "./session-book";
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
  | { readonly kind: "tab_gone"; readonly tabId: number }
  | { readonly kind: "tab_closed"; readonly tabId: number }
  | { readonly kind: "pending_due" }
  | { readonly kind: "tabs_missing"; readonly tabIds: readonly number[] }
  | { readonly kind: "stop"; readonly tabId: number }
  | { readonly kind: "stop_session"; readonly sessionId: string; readonly requestId: number }
  | { readonly kind: "desktop_paused"; readonly sessionId: string }
  | { readonly kind: "desktop_resumed"; readonly sessionId: string }
  | { readonly kind: "resume_recording"; readonly tabId: number }
  | { readonly kind: "title_delivered"; readonly sessionId: string };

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
      outcome.book = withSession(outcome.book, sessionId, { ...current, lastSeq: message.n });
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

// The page of a tab in a call went away: a reload, a navigation or a crash. The call ends
// unless the same tab resumes the session within the window.
function onTabGone(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held?.[1].phase !== "attached") return;
  const [sessionId, session] = held;
  outcome.book = withSession(outcome.book, sessionId, {
    phase: "away",
    tab: { kind: "known", tabId },
    awayAtMs: nowMs,
    lastSeq: session.lastSeq,
    recording: session.recording,
    stopRequestId: session.stopRequestId,
    title: session.title,
  });
  schedulePendingEnds(outcome, nowMs);
}

// A session whose tab no longer exists lost its page with no tab close seen: a browser restart
// or crash, or the extension was off. A restored tab may still resume it.
function onTabsMissing(outcome: Outcome, tabIds: readonly number[], nowMs: number) {
  for (const tabId of tabIds) {
    const held = sessionOfTab(outcome.book, tabId);
    if (!held) continue;
    const [sessionId, session] = held;
    if (session.phase === "ended") continue;
    const awayAtMs = session.phase === "away" ? session.awayAtMs : nowMs;
    const next: Session = {
      phase: "away",
      tab: { kind: "lost" },
      awayAtMs,
      lastSeq: session.lastSeq,
      recording: session.recording,
      stopRequestId: session.stopRequestId,
      title: session.title,
    };
    outcome.book = withSession(outcome.book, sessionId, next);
  }
  if (outcome.queued.length > 0 || outcome.book !== outcome.start)
    schedulePendingEnds(outcome, nowMs);
}

function onPendingDue(outcome: Outcome, nowMs: number) {
  for (const [sessionId, session] of Object.entries(outcome.book.sessions)) {
    if (session.phase === "away" && session.awayAtMs + RESUME_WINDOW_MS <= nowMs) {
      endSession(outcome, sessionId, "page_unload", session.awayAtMs);
    }
  }
  schedulePendingEnds(outcome, nowMs);
}

function apply(outcome: Outcome, input: SessionInput, nowMs: number): void {
  switch (input.kind) {
    case "tab_message":
      if (input.message.type === "event") onEvent(outcome, input.tabId, input.message, nowMs);
      else if (input.message.type === "resume")
        onResume(outcome, input.tabId, input.message.session_id, nowMs);
      return;
    case "tab_gone":
      onTabGone(outcome, input.tabId, nowMs);
      return;
    case "tab_closed": {
      const held = sessionOfTab(outcome.book, input.tabId);
      if (held) {
        // A person closing a tab that still showed the call chose to end it. Chrome documents no
        // order between the tab's port disconnect (which marks the session away) and this
        // removal, so a removal within CLOSE_ORDER_WINDOW_MS of the disconnect is that same
        // close. A session away for longer lost its page earlier (a crash or a reload), and the
        // close only ends the wait, so it ends as the drop it was.
        const [sessionId, session] = held;
        const isCloseOfShownCall =
          session.phase !== "away" || nowMs - session.awayAtMs <= CLOSE_ORDER_WINDOW_MS;
        if (isCloseOfShownCall) endSession(outcome, sessionId, "tab_closed", nowMs);
        else endSession(outcome, sessionId, "page_unload", session.awayAtMs);
      }
      schedulePendingEnds(outcome, nowMs);
      return;
    }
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
      onTitleDelivered(outcome, input.sessionId);
      return;
  }
}

/** The lifecycle's step. */
export function decide(book: SessionBook, input: SessionInput, nowMs: number): Decision {
  const outcome: Outcome = { start: book, book, queued: [], effects: [] };
  apply(outcome, input, nowMs);
  return { book: outcome.book, queued: outcome.queued, effects: outcome.effects };
}
