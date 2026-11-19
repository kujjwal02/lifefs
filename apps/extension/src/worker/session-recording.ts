// What the stop, pause, resume and title acks do to a session's recording state. Pure, like
// session-rules.ts, whose `decide` calls these.
import { RESUME_WINDOW_MS } from "../shared/names";
import {
  endSession,
  type Outcome,
  type Recording,
  sessionOfTab,
  withSession,
} from "./session-book";

export function onStop(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held) stopSession(outcome, held[0], nowMs);
}

// stop_session is the desktop app's Stop: the popup's Stop, found by session instead of tab. Each
// request id applies once: a host that sends it again after a closed port must not stop a session
// the user resumed in the popup since.
export function desktopStop(outcome: Outcome, sessionId: string, requestId: number, nowMs: number) {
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
    const title = session.title;
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: "stopped",
      title,
    });
  }
}

// The desktop's Pause holds a capturing session until its Resume. A stopped session stays
// stopped: its own Resume window still runs. A session whose page is away keeps the pause, and
// its tab hears it on resume.
export function desktopPaused(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind !== "capturing") return;
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: "paused" },
  });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    const title = session.title;
    outcome.effects.push({ kind: "recording_changed", tabId, sessionId, capture: "paused", title });
  }
}

export function desktopResumed(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind !== "paused") return;
  const recording: Recording = { kind: "capturing" };
  outcome.book = withSession(outcome.book, sessionId, { ...session, recording });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    const title = session.title;
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: "capturing",
      title,
    });
  }
}

// The app acked a `titled` event, so it holds the title. A rejected one (the host was paused)
// leaves the title owed, and the tab sends it again at its next entry to capturing.
export function onTitleDelivered(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended" || session.title === "delivered") return;
  outcome.book = withSession(outcome.book, sessionId, { ...session, title: "delivered" });
}

// Resume within the window continues the session. Later, the stopped session ends and the tab
// starts a new one on its next check.
export function onResumeRecording(outcome: Outcome, tabId: number, nowMs: number) {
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
  const title = session.title;
  outcome.effects.push({
    kind: "recording_changed",
    tabId,
    sessionId,
    capture: "capturing",
    title,
  });
}
