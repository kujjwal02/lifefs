import { commands } from "../gen/bindings";
import type { LiveCall } from "./schema";

/** Tells whatever captures the call on this Mac to stop, after the server ended the call. */
export async function relayStop(call: LiveCall): Promise<void> {
  switch (call.source) {
    case "meet":
      // The native host reads each request from the outbox and tells the extension to stop that
      // tab's session, so no tab of the call captures lines after Stop.
      for (const sessionId of call.session_ids) await commands.requestTabStop(sessionId);
      return;
    case "slack-huddle":
      // The huddle reader runs in the app; it keeps reading but sends nothing more of this huddle.
      for (const sessionId of call.session_ids) await commands.requestHuddleStop(sessionId);
      return;
    case "google-calendar":
    case "mc-legacy":
      // Nothing on this Mac captures these, so the server's stop is the whole stop.
      return;
    case "call-audio":
      // No call has this source: audio joins the call that Meet or the huddle reader opened.
      return;
  }
}
