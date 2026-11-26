// The page side of the worker's session lifecycle: what a tab's unload, port disconnect, removal
// and absence do to its session. Pure, called from `decide`. Chrome orders a port's messages
// before its disconnect and nothing else, so every other order is a state (session-book `TabPage`).
import {
  type AwayCause,
  endSession,
  type Outcome,
  pageGoneAtMs,
  pendingEndDueMs,
  type Session,
  schedulePendingEnds,
  sessionOfTab,
  withSession,
} from "./session-book";

// The tab's page posted `unloading` from `pagehide`: a reload, a navigation or a close, not a
// crash. A tab already removed with no word yet was closed. `callSeenAtMs` is when the page last
// showed the call, so a close after the call controls vanished ends at the vanish.
export function onUnloading(
  outcome: Outcome,
  tabId: number,
  sessionId: string,
  callSeenAtMs: number,
) {
  const session = outcome.book.sessions[sessionId];
  if (session?.phase !== "attached" || session.tabId !== tabId) return;
  switch (session.page.kind) {
    case "shown":
      outcome.book = withSession(outcome.book, sessionId, {
        ...session,
        page: { kind: "unloading", callSeenAtMs },
      });
      return;
    case "unloading":
      return;
    case "removed":
      endSession(
        outcome,
        sessionId,
        "tab_closed",
        Math.min(callSeenAtMs, session.page.removedAtMs),
      );
      return;
  }
}

// The tab's port disconnected. Messages on a port arrive before its disconnect, so by now the
// page has said `unloading` if it was going to.
export function onTabGone(outcome: Outcome, tabId: number, atMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held?.[1].phase !== "attached") return;
  const [sessionId, session] = held;
  let cause: "unloaded" | "lost";
  let awayAtMs = atMs;
  switch (session.page.kind) {
    case "shown":
      cause = "lost";
      break;
    case "unloading":
      cause = "unloaded";
      awayAtMs = session.page.callSeenAtMs;
      break;
    case "removed":
      // Removed, then gone with no `unloading`: the page crashed before the close.
      endSession(outcome, sessionId, "page_unload", session.page.removedAtMs);
      schedulePendingEnds(outcome, atMs);
      return;
  }
  outcome.book = withSession(outcome.book, sessionId, {
    phase: "away",
    tab: { kind: "known", tabId },
    awayAtMs,
    cause,
    lastSeq: session.lastSeq,
    recording: session.recording,
    stopRequestId: session.stopRequestId,
    resumeRequestId: session.resumeRequestId,
  });
  schedulePendingEnds(outcome, atMs);
}

// The tab was removed. A person closing a tab that still showed the call chose to end it
// (decision 55); a page that crashed first was a drop. Which one is known from `unloading`, never
// from the time between the removal and the disconnect.
export function onTabClosed(outcome: Outcome, tabId: number, atMs: number) {
  const held = sessionOfTab(outcome.book, tabId);
  if (held) {
    const [sessionId, session] = held;
    switch (session.phase) {
      case "attached":
        switch (session.page.kind) {
          case "shown":
            outcome.book = withSession(outcome.book, sessionId, {
              ...session,
              page: { kind: "removed", removedAtMs: atMs },
            });
            break;
          case "unloading":
            endSession(outcome, sessionId, "tab_closed", session.page.callSeenAtMs);
            break;
          case "removed":
            break;
        }
        break;
      case "away":
        switch (session.cause) {
          case "unloaded":
            endSession(outcome, sessionId, "tab_closed", session.awayAtMs);
            break;
          case "lost":
            endSession(outcome, sessionId, "page_unload", session.awayAtMs);
            break;
        }
        break;
      case "ended":
        break;
    }
  }
  schedulePendingEnds(outcome, atMs);
}

// A session whose tab no longer exists lost its page with no tab close seen: a browser restart
// or crash, or the extension was off. A restored tab may still resume it. An attached page went
// when it was last heard from, not when the worker noticed, which can be hours after a restart.
export function onTabsMissing(outcome: Outcome, tabIds: readonly number[], nowMs: number) {
  for (const tabId of tabIds) {
    const held = sessionOfTab(outcome.book, tabId);
    if (!held) continue;
    const [sessionId, session] = held;
    if (session.phase === "ended") continue;
    const next: Session = {
      phase: "away",
      tab: { kind: "lost" },
      ...awayOfMissing(session),
      lastSeq: session.lastSeq,
      recording: session.recording,
      stopRequestId: session.stopRequestId,
      resumeRequestId: session.resumeRequestId,
    };
    outcome.book = withSession(outcome.book, sessionId, next);
  }
  // Always: Chrome may drop alarms over a restart, so a book that did not change still needs one.
  schedulePendingEnds(outcome, nowMs);
}

function awayOfMissing(session: Session & { readonly phase: "attached" | "away" }): {
  readonly awayAtMs: number;
  readonly cause: AwayCause;
} {
  if (session.phase === "away") return { awayAtMs: session.awayAtMs, cause: session.cause };
  switch (session.page.kind) {
    case "shown":
      return { awayAtMs: session.lastHeardAtMs, cause: "lost" };
    case "unloading":
      return { awayAtMs: session.page.callSeenAtMs, cause: "unloaded" };
    case "removed":
      return { awayAtMs: session.page.removedAtMs, cause: "lost" };
  }
}

export function onPendingDue(outcome: Outcome, nowMs: number) {
  for (const [sessionId, session] of Object.entries(outcome.book.sessions)) {
    const dueMs = pendingEndDueMs(session);
    if (dueMs === undefined || dueMs > nowMs) continue;
    switch (session.phase) {
      case "away":
        endSession(outcome, sessionId, "page_unload", session.awayAtMs);
        break;
      case "attached": {
        // Removed or unloading, and the port's disconnect never came: the worker restarted
        // between them, and no page resumed the session since.
        const goneAtMs = pageGoneAtMs(session.page);
        if (goneAtMs !== undefined) endSession(outcome, sessionId, "page_unload", goneAtMs);
        break;
      }
      case "ended":
        break;
    }
  }
  schedulePendingEnds(outcome, nowMs);
}
