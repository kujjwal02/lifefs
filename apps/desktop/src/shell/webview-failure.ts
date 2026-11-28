// Failures only a page sees, which the app logs because a webview has no log sink. Every window
// holds the `report_webview_failure` grant. Outside the app there is no log to report to.
import { isTauri } from "@tauri-apps/api/core";
import { commands as appCommands, type WebviewFailure } from "../gen/bindings";

/** Logs `failure` by its kind. A refused report is dropped: the log was the place to report it. */
export function reportFailure(failure: WebviewFailure): void {
  if (!isTauri()) return;
  appCommands.reportWebviewFailure(failure).catch(() => undefined);
}

/** A crashed screen or window, for the crash boundary. */
export function reportCrash(): void {
  reportFailure("screen_crashed");
}
