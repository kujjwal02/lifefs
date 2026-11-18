import { commands } from "../gen/bindings";
import type { LiveCall } from "./schema";

/** Tells the call's capture to stop after the server ended the call. */
export async function relayStopToTab(call: LiveCall): Promise<void> {
  switch (call.source) {
    case "meet":
      // The native host reads the request from the outbox and tells the extension to stop the
      // tab's session, so lines after Stop are not captured.
      await commands.requestTabStop(call.session_id);
      return;
    case "slack-huddle":
    case "google-calendar":
    case "mc-legacy":
      // No browser tab captures these, so the server's stop is the whole stop.
      return;
  }
}
