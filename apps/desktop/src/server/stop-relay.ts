import { commands } from "../gen/bindings";
import type { LiveCall } from "./schema";

/** Tells whatever captures the call on this Mac to stop, after the server ended the call. */
export async function relayStop(call: LiveCall): Promise<void> {
  switch (call.source) {
    case "meet":
      // The native host reads the request from the outbox and tells the extension to stop the
      // tab's session, so lines after Stop are not captured.
      await commands.requestTabStop(call.session_id);
      return;
    case "slack-huddle":
      // The huddle reader runs in the app; it keeps reading but sends nothing more of this huddle.
      await commands.requestHuddleStop(call.session_id);
      return;
    case "google-calendar":
    case "mc-legacy":
      // Nothing on this Mac captures these, so the server's stop is the whole stop.
      return;
  }
}
