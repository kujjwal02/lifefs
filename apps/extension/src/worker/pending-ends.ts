// When an open session's wait ends, and the one alarm that wakes the worker for the earliest. Pure.
import { RESUME_WINDOW_MS } from "../shared/names";
import type { Outcome, Session, TabPage } from "./session-book";

const MIN_ALARM_DELAY_MS = 1000;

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
