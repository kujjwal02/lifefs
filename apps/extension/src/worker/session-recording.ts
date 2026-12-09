// What the user's Stop and Resume and the host's refusal do to a session's recording state. Pure,
// like session-rules.ts, whose `decide` calls these.
import { RESUME_WINDOW_MS } from "../shared/names";
import {
  endSession,
  isRefusedRecording,
  type Outcome,
  type Recording,
  type SessionRefusal,
  sessionOfTab,
  withSession,
} from "./session-book";

/** `pressedAtMs` is when the user pressed Stop, so time the press spent queued is not recorded. */
export function onStop(outcome: Outcome, tabId: number, pressedAtMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held) stopSession(outcome, held[0], pressedAtMs);
}

/** The shortcut pressed away from a Meet call: every session that records stops. */
export function onStopEvery(outcome: Outcome, nowMs: number) {
  for (const sessionId of Object.keys(outcome.book.sessions)) {
    stopSession(outcome, sessionId, nowMs);
  }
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

// A session whose page is away (a reload) keeps the stop with its time, and its tab hears both on
// resume. Only a capturing session stops, or one a desktop Resume waits to restart: a refused one
// records nothing to stop.
function stopSession(outcome: Outcome, sessionId: string, stoppedAtMs: number) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (session.recording.kind !== "capturing" && session.recording.kind !== "resuming") return;
  const recording: Recording = { kind: "stopped", stoppedAtMs };
  outcome.book = withSession(outcome.book, sessionId, { ...session, recording });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: "stopped",
      atMs: stoppedAtMs,
    });
  }
}

// The host refuses a call that started while Meet was paused (declined), or one whose start it
// never saw (unjudged), and answers each of its events so. The first answer marks the session for
// its whole life, whatever it was doing: a Stop the user pressed before the answer came changes
// nothing the host stores. A session whose page is away keeps the mark, and its tab hears it on
// resume.
export function onRefused(
  outcome: Outcome,
  sessionId: string,
  refusal: SessionRefusal,
  nowMs: number,
) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (isRefusedRecording(session.recording)) return;
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: refusal },
  });
  if (session.phase === "attached") {
    const tabId = session.tabId;
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: refusal,
      atMs: nowMs,
    });
  }
}

// Resume within the window continues the session. Later, the stopped session ends and the tab
// starts a new one on its next check. The session ended when its window closed, not at the late
// Resume press, so the call's end does not take in the time it sat stopped.
export function onResumeRecording(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held) resumeSession(outcome, held[0], nowMs);
}

// resume_session is the desktop menu's Resume of a session it stopped: the popup's Resume, found
// by session instead of tab. Each request id applies once, as for stop_session. Unlike the
// popup's, it also reaches a session whose page is away, which records again when it comes back,
// and a capturing session whose tab never heard the menu's Stop: the server may have recorded
// that Stop, and only the tab's resume line opens its call again, so the tab says it resumed.
export function desktopResume(
  outcome: Outcome,
  sessionId: string,
  requestId: number,
  nowMs: number,
) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  if (requestId <= session.resumeRequestId) return;
  outcome.book = withSession(outcome.book, sessionId, { ...session, resumeRequestId: requestId });
  if (session.phase === "away") {
    resumeAwaySession(outcome, sessionId, nowMs);
    return;
  }
  if (session.recording.kind === "capturing") {
    const tabId = session.tabId;
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: "capturing",
      atMs: nowMs,
    });
    return;
  }
  resumeSession(outcome, sessionId, nowMs);
}

// The away page's tab hears the Resume when it comes back (`onResume` in session-rules.ts). A
// Resume past the window ends the session at the window's end, as for an attached one. A capturing
// session may have missed a Stop the server recorded, so it waits as `resuming` too, and its tab
// says it resumed, as an attached capturing session's tab does.
function resumeAwaySession(outcome: Outcome, sessionId: string, nowMs: number) {
  const session = outcome.book.sessions[sessionId];
  if (session?.phase !== "away") return;
  const recording = session.recording;
  switch (recording.kind) {
    case "stopped":
      if (nowMs > recording.stoppedAtMs + RESUME_WINDOW_MS) {
        endSession(outcome, sessionId, "stopped", recording.stoppedAtMs + RESUME_WINDOW_MS);
        return;
      }
      break;
    case "capturing":
      break;
    case "resuming":
    case "declined":
    case "unjudged":
      return;
  }
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: "resuming" },
  });
}

// Only an attached, stopped session resumes: a page that is away hears nothing to resume.
function resumeSession(outcome: Outcome, sessionId: string, nowMs: number) {
  const session = outcome.book.sessions[sessionId];
  if (session?.phase !== "attached" || session.recording.kind !== "stopped") return;
  const tabId = session.tabId;
  const windowEndMs = session.recording.stoppedAtMs + RESUME_WINDOW_MS;
  if (nowMs > windowEndMs) {
    endSession(outcome, sessionId, "stopped", windowEndMs);
    outcome.effects.push({ kind: "session_ended", tabId, sessionId });
    return;
  }
  outcome.book = withSession(outcome.book, sessionId, {
    ...session,
    recording: { kind: "capturing" },
  });
  outcome.effects.push({
    kind: "recording_changed",
    tabId,
    sessionId,
    capture: "capturing",
    atMs: nowMs,
  });
}
