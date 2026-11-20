// What the stop, pause, resume and title acks do to a session's recording state. Pure, like
// session-rules.ts, whose `decide` calls these.
import { RESUME_WINDOW_MS } from "../shared/names";
import {
  endSession,
  type Outcome,
  type Recording,
  sessionOfTab,
  type TitleDelivery,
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

// A capturing session whose `titled` the paused host refused hears "capturing" again, so its tab
// resends the title. The worker may never see the pause itself: a call that starts paused and
// resumes before the host's first relay gets `recording` as the host's first word. The resend
// answers the refusal, so the title is owed again until the host answers the new `titled`; an
// away tab keeps "refused" and resends when it returns to capturing.
export function desktopResumed(outcome: Outcome, sessionId: string) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended") return;
  const isTitleRefused = session.recording.kind === "capturing" && session.title === "refused";
  if (session.recording.kind !== "paused" && !isTitleRefused) return;
  const recording: Recording = { kind: "capturing" };
  if (session.phase === "attached") {
    const tabId = session.tabId;
    const title = session.title;
    const owed: TitleDelivery = title === "refused" ? "owed" : title;
    outcome.book = withSession(outcome.book, sessionId, { ...session, recording, title: owed });
    outcome.effects.push({
      kind: "recording_changed",
      tabId,
      sessionId,
      capture: "capturing",
      title,
    });
    return;
  }
  outcome.book = withSession(outcome.book, sessionId, { ...session, recording });
}

// The host's answer to a `titled` event settles the title, not a pause edge the worker may miss.
// An ack means the host stored it. A pause refusal is the host's word that Meet is paused, so the
// next `recording` from the host prompts a resend. A title once delivered stays delivered.
export function onTitleDelivered(
  outcome: Outcome,
  sessionId: string,
  verdict: "acked" | "refused",
) {
  const session = outcome.book.sessions[sessionId];
  if (session === undefined || session.phase === "ended" || session.title === "delivered") return;
  const title = titleAfter(verdict);
  if (session.title === title) return;
  outcome.book = withSession(outcome.book, sessionId, { ...session, title });
}

function titleAfter(verdict: "acked" | "refused"): TitleDelivery {
  switch (verdict) {
    case "acked":
      return "delivered";
    case "refused":
      return "refused";
  }
}

// Resume within the window continues the session. Later, the stopped session ends and the tab
// starts a new one on its next check. The session ended when its window closed, not at the late
// Resume press, so the call's end does not take in the time it sat stopped.
export function onResumeRecording(outcome: Outcome, tabId: number, nowMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held?.[1].phase !== "attached" || held[1].recording.kind !== "stopped") return;
  const [sessionId, session] = held;
  const windowEndMs = held[1].recording.stoppedAtMs + RESUME_WINDOW_MS;
  if (nowMs > windowEndMs) {
    endSession(outcome, sessionId, "stopped", windowEndMs);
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
