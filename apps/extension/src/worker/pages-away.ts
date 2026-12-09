// Tells the app which sessions wait for their tab to come back, so it does not take a closed or
// reloaded tab for a call that stopped recording (protocol 11, `pages_away`).
// Behaviour from meeting-capture `extension/background.js:109-116` at 9ea7e3a.
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import { pendingEndDueMs } from "./pending-ends";
import type { SessionBook } from "./session-book";
import type { WorkerContext } from "./worker-context";

// What the app last heard on this port, as the sorted session ids joined. Undefined after a
// welcome: a new host has heard nothing. In memory only: a restarted worker sends once more.
let lastSentKey: string | undefined;

/** A new port's host knows no sessions away, so the next report goes out even when unchanged. */
export function forgetSentPagesAway(): void {
  lastSentKey = undefined;
}

/** Sends the sessions with a pending end when they differ from the last report on this port. */
export function reportPagesAway(context: WorkerContext, book: SessionBook): void {
  const sessionIds = Object.entries(book.sessions)
    .filter(([, session]) => pendingEndDueMs(session) !== undefined)
    .map(([sessionId]) => sessionId)
    .sort();
  const key = JSON.stringify(sessionIds);
  if (key === lastSentKey) return;
  const message: ExtensionMessage = { type: "pages_away", session_ids: sessionIds };
  if (context.native.send(message)) lastSentKey = key;
}
