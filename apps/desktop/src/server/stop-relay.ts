import type { LiveCall } from "./schema";

/** Tells the call's capture to stop after the server ended the call. */
export function relayStopToTab(call: LiveCall): Promise<void> {
  switch (call.source) {
    case "meet":
      // The Meet tab stops through the host: a Tauri command calls `Outbox::request_stop` with
      // the call's `session_id`. Both land from the wire and intake agents; until then the tab
      // keeps capturing after Stop.
      return Promise.resolve();
    case "slack-huddle":
    case "google-calendar":
    case "mc-legacy":
      // No browser tab captures these, so the server's stop is the whole stop.
      return Promise.resolve();
  }
}
