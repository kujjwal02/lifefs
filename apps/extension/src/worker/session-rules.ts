// The worker's session lifecycle. Pure: no chrome.*, no clock. background.ts reads the state,
// calls `decide`, writes the next state and the queued event messages in one storage write, and
// then runs the effects.
//
// A session is one call in one tab. Its events carry seq = the content script's event number n,
// so seq runs 1, 2, 3 ... per session and survives a worker restart. An event the worker makes
// itself (a call_ended) takes the next seq, and the session is ended from then on: any later
// event of it is dropped, so no seq is ever used twice.
import { RESUME_WINDOW_MS } from "../shared/names";
import type { TabToWorker } from "../shared/tab-messages";
import {
  attachTab,
  type Effect,
  endSession,
  type Outcome,
  pruneEnded,
  type QueuedEvent,
  queueEvent,
  type Recording,
  schedulePendingEnds,
  type Session,
  type SessionBook,
  sessionOfTab,
  withSession,
} from "./session-book";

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
  | { readonly kind: "resume_recording"; readonly tabId: number };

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
  if (known && known.lastSeq >= message.n) {
    outcome.effects.push(stored);
    return;
  }
  if (known?.phase === "ended") {
    // Kept events of a session the worker already ended (a reload after the resume window) are
    // sent as late lines. The server rejoins them to the call or files them.
    outcome.book = withSession(outcome.book, sessionId, { ...known, lastSeq: message.n });
    queueEvent(outcome, sessionId, message.n, message.event);
    outcome.effects.push(stored, { kind: "session_ended", tabId, sessionId });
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
    const ended: Session = { phase: "ended", lastSeq: message.n, endedAtMs: nowMs };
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
    outcome.effects.push({ kind: "recording_state", tabId, sessionId, capture });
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

function onStop(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held) stopSession(outcome, held[0], nowMs);
}

// stop_session is the desktop app's Stop: the popup's Stop, found by session instead of tab. Each
// request id applies once: a host that sends it again after a closed port must not stop a session
// the user resumed in the popup since.
function desktopStop(outcome: Outcome, sessionId: string, requestId: number, nowMs: number) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (requestId <= session.stopRequestId) return;
  outcome.book = withSession(outcome.book, sessionId, { ...session, stopRequestId: requestId });
  stopSession(outcome, sessionId, nowMs);
}

// A session whose page is away (a reload) keeps the stop, and its tab hears it on resume.
function stopSession(outcome: Outcome, sessionId: string, nowMs: number) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind === "stopped") return;
  const recording: Recording = { kind: "stopped", stoppedAtMs: nowMs };
  outcome.book = withSession(outcome.book, sessionId, { ...session, recording });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    outcome.effects.push({ kind: "recording_changed", tabId, sessionId, capture: "stopped" });
  }
}

// The desktop's Pause holds a capturing session until its Resume. A stopped session stays
// stopped: its own Resume window still runs. A session whose page is away keeps the pause, and
// its tab hears it on resume.
function desktopPaused(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind !== "capturing") return;
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: "paused" },
  });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    outcome.effects.push({ kind: "recording_changed", tabId, sessionId, capture: "paused" });
  }
}

function desktopResumed(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind !== "paused") return;
  const recording: Recording = { kind: "capturing" };
  outcome.book = withSession(outcome.book, sessionId, { ...session, recording });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    outcome.effects.push({ kind: "recording_changed", tabId, sessionId, capture: "capturing" });
  }
}

// Resume within the window continues the session. Later, the stopped session ends and the tab
// starts a new one on its next check.
function onResumeRecording(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held?.[1].phase !== "attached" || held[1].recording.kind !== "stopped") return;
  const [sessionId, session] = held;
  const stoppedAtMs = held[1].recording.stoppedAtMs;
  if (nowMs - stoppedAtMs > RESUME_WINDOW_MS) {
    endSession(outcome, sessionId, "stopped", nowMs);
    outcome.effects.push({ kind: "session_ended", tabId, sessionId });
    return;
  }
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: "capturing" },
  });
  outcome.effects.push({ kind: "recording_changed", tabId, sessionId, capture: "capturing" });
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
        // A person closing a tab that still showed the call chose to end it. A session already
        // away lost its page earlier (a crash or a reload), and the close only ends the wait,
        // so it ends as the drop it was.
        const [sessionId, session] = held;
        if (session.phase === "away")
          endSession(outcome, sessionId, "page_unload", session.awayAtMs);
        else endSession(outcome, sessionId, "tab_closed", nowMs);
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
  }
}

/** The lifecycle's step. */
export function decide(book: SessionBook, input: SessionInput, nowMs: number): Decision {
  const outcome: Outcome = { start: book, book, queued: [], effects: [] };
  apply(outcome, input, nowMs);
  return { book: outcome.book, queued: outcome.queued, effects: outcome.effects };
}
