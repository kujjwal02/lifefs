// The worker's book of call sessions and the step helpers `decide` builds on. Pure.
import { callEnded, type CallEndReason, type CallEvent } from "../shared/call-events";
import { JUDGED_STARTS_SPAN_MS } from "../gen/JudgedStartsSpan";
import { MAX_QUEUED_MESSAGE_BYTES } from "../shared/message-bounds";
import { RESUME_WINDOW_MS } from "../shared/names";
import { type Capture, isRefused } from "../shared/tab-messages";
import type { CapturingSession } from "../tab-video/wanted-tab";
import type { ErrorKind } from "../shared/worker-state";

// An ended session is kept so a late event of it is numbered after the worker's own end, not
// under a seq the end holds. It is kept for twice the host's judgement span: a session's start
// is judged at most one span after it, and the judgement lasts one span. So an event of a session
// the worker forgot meets no judgement on the host, which refuses it as unjudged and stores
// nothing under its key.
const ENDED_SESSION_KEPT_MS = JUDGED_STARTS_SPAN_MS * 2;
const MIN_ALARM_DELAY_MS = 1000;

export type Recording =
  | { readonly kind: "capturing" }
  | { readonly kind: "stopped"; readonly stoppedAtMs: number }
  /** The desktop's Resume of a stopped session came while its page was away (a reload). The page
   * records again when it comes back, and its tab then says it resumed, so the server's stopped
   * call opens again. */
  | { readonly kind: "resuming" }
  /** The host refused the call at its start: Meet was paused then. It lasts the session's life. */
  | { readonly kind: "declined" }
  /** The host never saw the call's start, so it refuses the call. It lasts the session's life. */
  | { readonly kind: "unjudged" };

/** The host's refusal of a whole session. */
export type SessionRefusal = Extract<Recording["kind"], "declined" | "unjudged">;

/** Whether the host refused the whole session, by the tab's rule. `resuming` is never refused. */
export function isRefusedRecording(recording: Recording): boolean {
  return recording.kind !== "resuming" && isRefused(recording.kind);
}

/** The tab of a session whose page went away. "lost" after a browser restart or crash. */
type AwayTab = { readonly kind: "known"; readonly tabId: number } | { readonly kind: "lost" };

/**
 * What the worker knows of an attached session's page. Chrome documents no order between a tab's
 * removal and its port's disconnect, but a port delivers its messages before its disconnect, and
 * the page posts `unloading` on `pagehide` (a crash posts nothing). So each order is a state:
 * `unloading` then removal, or removal then `unloading`, is a close; removal then a disconnect with
 * no `unloading` is a crash.
 */
export type TabPage =
  | { readonly kind: "shown" }
  /** `callSeenAtMs` is when the page last showed the call: when its call controls vanished, or
   * the unload itself when they still showed. A session that ends from here ends then. */
  | { readonly kind: "unloading"; readonly callSeenAtMs: number }
  | { readonly kind: "removed"; readonly removedAtMs: number };

/** Why an away session's page went: it unloaded (reload, navigation, close) or was lost (crash). */
export type AwayCause = "unloaded" | "lost";

/** An open session. `stopRequestId` and `resumeRequestId` are the newest desktop Stop and Resume
 * requests it applied, 0 for none. */
export type Session =
  | {
      readonly phase: "attached";
      readonly tabId: number;
      readonly page: TabPage;
      /** When the tab last sent an event or resumed: a page lost with no word ended about then. */
      readonly lastHeardAtMs: number;
      readonly lastSeq: number;
      readonly recording: Recording;
      readonly stopRequestId: number;
      readonly resumeRequestId: number;
    }
  | {
      readonly phase: "away";
      readonly tab: AwayTab;
      readonly awayAtMs: number;
      readonly cause: AwayCause;
      readonly lastSeq: number;
      readonly recording: Recording;
      readonly stopRequestId: number;
      readonly resumeRequestId: number;
    }
  | {
      readonly phase: "ended";
      /** The newest seq queued for the session, the worker's own end included. */
      readonly lastSeq: number;
      /** The newest event number `n` the tab sent. Kept apart from `lastSeq`, because a worker end
       * takes a seq the tab never numbered, and a kept tab event with that `n` is still new. */
      readonly lastTabN: number;
      readonly endedAtMs: number;
    };

/** A session that has not ended: attached to its tab, or away from it. */
export type OpenSession = Exclude<Session, { readonly phase: "ended" }>;

export interface SessionBook {
  readonly sessions: Readonly<Record<string, Session>>;
}

export const emptyBook: SessionBook = { sessions: {} };

/** An event message for the app, as it is queued and sent. */
export interface QueuedEvent {
  readonly type: "event";
  readonly seq: number;
  readonly session_id: string;
  readonly event: CallEvent;
}

export type Effect =
  | {
      readonly kind: "stored";
      readonly tabId: number;
      readonly sessionId: string;
      readonly n: number;
    }
  | { readonly kind: "session_ended"; readonly tabId: number; readonly sessionId: string }
  | {
      readonly kind: "recording_state";
      readonly tabId: number;
      readonly sessionId: string;
      readonly capture: Capture;
    }
  | {
      readonly kind: "recording_changed";
      readonly tabId: number;
      readonly sessionId: string;
      readonly capture: Capture;
      /** When the change happened. The tab's stop or resume line carries it. */
      readonly atMs: number;
    }
  | { readonly kind: "set_discardable"; readonly tabId: number; readonly isDiscardable: boolean }
  | { readonly kind: "set_pending_alarm"; readonly whenMs: number }
  | { readonly kind: "clear_pending_alarm" }
  | {
      readonly kind: "fault";
      readonly fault: ErrorKind;
      readonly sessionId: string;
      readonly seq: number;
    };

/** A decision in progress. `start` is the book the step began with. */
export interface Outcome {
  readonly start: SessionBook;
  book: SessionBook;
  readonly queued: QueuedEvent[];
  readonly effects: Effect[];
}

export function withSession(book: SessionBook, sessionId: string, session: Session): SessionBook {
  return { sessions: { ...book.sessions, [sessionId]: session } };
}

/** The session the tab holds now: attached to it, or away from it with the tab known. */
export function sessionOfTab(book: SessionBook, tabId: number): [string, OpenSession] | undefined {
  for (const [sessionId, session] of Object.entries(book.sessions)) {
    if (session.phase === "attached" && session.tabId === tabId) return [sessionId, session];
    if (session.phase === "away" && session.tab.kind === "known" && session.tab.tabId === tabId)
      return [sessionId, session];
  }
  return undefined;
}

function isOpen(session: Session): session is OpenSession {
  return session.phase !== "ended";
}

/** The sessions that capture now, with their tabs. Tab video records one of them. */
export function capturingSessions(book: SessionBook): CapturingSession[] {
  return Object.entries(book.sessions).flatMap(([sessionId, session]) =>
    session.phase === "attached" && session.recording.kind === "capturing"
      ? [{ sessionId, tabId: session.tabId }]
      : [],
  );
}

/** Whether the session records content now: not stopped, refused or ended. */
export function isCapturing(book: SessionBook, sessionId: string): boolean {
  const session = book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return false;
  return session.recording.kind === "capturing";
}

export function hasOpenSessions(book: SessionBook): boolean {
  return Object.values(book.sessions).some(isOpen);
}

const utf8 = new TextEncoder();

/**
 * Queues an event for the app, unless its message is over `MAX_QUEUED_MESSAGE_BYTES`. The host
 * cannot take such a frame, and the worker replays its queue oldest first, so one queued would
 * hold back every later event. The refusal is a fault in the debug report; the seq stays used.
 */
export function queueEvent(
  outcome: Outcome,
  sessionId: string,
  seq: number,
  event: CallEvent,
): void {
  const message: QueuedEvent = { type: "event", seq, session_id: sessionId, event };
  if (utf8.encode(JSON.stringify(message)).length > MAX_QUEUED_MESSAGE_BYTES) {
    outcome.effects.push({ kind: "fault", fault: "event_oversized", sessionId, seq });
    return;
  }
  outcome.queued.push(message);
}

/** The book without the ended sessions past their kept span. The same book when none is. */
export function pruneEnded(book: SessionBook, nowMs: number): SessionBook {
  const entries = Object.entries(book.sessions);
  const kept = entries.filter(
    ([, session]) =>
      session.phase !== "ended" || nowMs - session.endedAtMs <= ENDED_SESSION_KEPT_MS,
  );
  if (kept.length === entries.length) return book;
  return { sessions: Object.fromEntries(kept) };
}

/** Ends a session the worker tracks, with a call_ended of its own at the next seq. Tab events
 * that arrive later take the seqs after it (`onEvent`), so no seq is used twice. */
export function endSession(
  outcome: Outcome,
  sessionId: string,
  reason: CallEndReason,
  atMs: number,
): void {
  const session = outcome.book.sessions[sessionId];
  if (!session || session.phase === "ended") return;
  const seq = session.lastSeq + 1;
  if (session.phase === "attached") {
    outcome.effects.push({ kind: "set_discardable", tabId: session.tabId, isDiscardable: true });
  }
  const ended: Session = {
    phase: "ended",
    lastSeq: seq,
    lastTabN: session.lastSeq,
    endedAtMs: atMs,
  };
  outcome.book = withSession(outcome.book, sessionId, ended);
  queueEvent(outcome, sessionId, seq, callEnded(atMs, reason));
}

/** A tab starts or resumes a session. Any other session of that tab is over. */
export function attachTab(outcome: Outcome, tabId: number, sessionId: string, nowMs: number): void {
  const previous = sessionOfTab(outcome.book, tabId);
  if (previous && previous[0] !== sessionId) {
    const unloadedMs = previous[1].phase === "away" ? previous[1].awayAtMs : nowMs;
    endSession(outcome, previous[0], "page_unload", unloadedMs);
  }
  const known = outcome.book.sessions[sessionId];
  const lastSeq = known?.lastSeq ?? 0;
  const isKnownOpen = known !== undefined && known.phase !== "ended";
  outcome.book = withSession(outcome.book, sessionId, {
    phase: "attached",
    tabId,
    page: { kind: "shown" },
    lastHeardAtMs: nowMs,
    lastSeq,
    recording: isKnownOpen ? known.recording : { kind: "capturing" },
    stopRequestId: isKnownOpen ? known.stopRequestId : 0,
    resumeRequestId: isKnownOpen ? known.resumeRequestId : 0,
  });
  outcome.effects.push({ kind: "set_discardable", tabId, isDiscardable: false });
}

/** When an open session's wait ends: an away page's resume window, or a page going whose port
 * never disconnected (the worker restarted between the two). */
export function pendingEndDueMs(session: Session): number | undefined {
  switch (session.phase) {
    case "away":
      return session.awayAtMs + RESUME_WINDOW_MS;
    case "attached": {
      const goneAtMs = pageGoneAtMs(session.page);
      return goneAtMs === undefined ? undefined : goneAtMs + RESUME_WINDOW_MS;
    }
    case "ended":
      return undefined;
  }
}

/** When a going page last showed the call; undefined while it shows. */
export function pageGoneAtMs(page: TabPage): number | undefined {
  switch (page.kind) {
    case "shown":
      return undefined;
    case "unloading":
      return page.callSeenAtMs;
    case "removed":
      return page.removedAtMs;
  }
}

/** The pending end alarm falls due at the earliest open session's wait end. */
export function schedulePendingEnds(outcome: Outcome, nowMs: number): void {
  const dueTimes = Object.values(outcome.book.sessions).flatMap((session) => {
    const dueMs = pendingEndDueMs(session);
    return dueMs === undefined ? [] : [dueMs];
  });
  if (dueTimes.length === 0) {
    outcome.effects.push({ kind: "clear_pending_alarm" });
    return;
  }
  outcome.effects.push({
    kind: "set_pending_alarm",
    whenMs: Math.max(Math.min(...dueTimes), nowMs + MIN_ALARM_DELAY_MS),
  });
}
