// Runs one session input: reads the book, calls the pure `decide`, writes the next book with
// its queued events in one storage write, sends the events, and runs the effects.
import { type Effect, type SessionBook } from "./session-book";
import { noteError } from "./error-log";
import { decide, type SessionInput } from "./session-rules";
import { refreshLooks, sendPagesAway, type WorkerContext } from "./worker-context";
import { commit, readBook } from "./worker-storage";

const PENDING_END_ALARM = "lifefs-meet-pending-end";
export { PENDING_END_ALARM };

async function runEffect(context: WorkerContext, effect: Effect): Promise<void> {
  switch (effect.kind) {
    case "stored":
      context.tabs.tell(effect.tabId, {
        type: "stored",
        session_id: effect.sessionId,
        n: effect.n,
      });
      return;
    case "session_ended":
      context.tabs.tell(effect.tabId, { type: "session_ended", session_id: effect.sessionId });
      return;
    case "recording_state":
      context.tabs.tell(effect.tabId, {
        type: "recording_state",
        session_id: effect.sessionId,
        is_stopped: effect.isStopped,
      });
      return;
    case "recording_changed":
      context.tabs.tell(effect.tabId, {
        type: "recording_changed",
        session_id: effect.sessionId,
        is_stopped: effect.isStopped,
      });
      return;
    case "set_discardable":
      await chrome.tabs
        .update(effect.tabId, { autoDiscardable: effect.isDiscardable })
        .catch(() => undefined);
      return;
    case "set_pending_alarm":
      await chrome.alarms.create(PENDING_END_ALARM, { when: effect.whenMs });
      return;
    case "clear_pending_alarm":
      await chrome.alarms.clear(PENDING_END_ALARM);
      return;
    case "fault":
      await noteError({ kind: effect.fault, session_id: effect.sessionId, seq: effect.seq });
      return;
    case "tell_app":
      // A press while the app is away reaches it on welcome: the book keeps the stop.
      if (!context.native.send({ type: effect.type, session_id: effect.sessionId })) {
        void context.native.ensure();
      }
      return;
  }
}

/** Applies one input to the stored book. Call it on the serial chain. */
export async function apply(context: WorkerContext, input: SessionInput): Promise<SessionBook> {
  const book = await readBook();
  const decision = decide(book, input, Date.now());
  if (decision.book !== book) await commit(decision.book, decision.queued);
  for (const message of decision.queued) {
    if (!context.native.send(message)) void context.native.ensure();
  }
  for (const effect of decision.effects) await runEffect(context, effect);
  if (decision.book !== book) {
    sendPagesAway(context, decision.book);
    await refreshLooks();
  }
  return decision.book;
}
