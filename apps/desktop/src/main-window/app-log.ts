// What the main window tells the app about itself: failures only the page sees, which the app
// logs because a webview has no log sink, and whether a note draft would be lost on close. Both
// commands are granted to the main window only. Outside the app there is neither.
import { isTauri } from "@tauri-apps/api/core";
import {
  commands as appCommands,
  type DraftState as AppDraftState,
  type WebviewFailure,
} from "../gen/bindings";
import type { DraftState } from "./shell-state";

/** Logs `failure` by its kind. A refused report is dropped: the log was the place to report it. */
export function reportFailure(failure: WebviewFailure): void {
  if (!isTauri()) return;
  appCommands.reportWebviewFailure(failure).catch(() => undefined);
}

/** A crashed screen or window, for the crash boundary. */
export function reportCrash(): void {
  reportFailure("screen_crashed");
}

/** Tells the app whether closing the window or quitting must ask about a note draft first. */
export function reportDraft(draft: DraftState): void {
  if (!isTauri()) return;
  // A refused report leaves the app's last state; the close then asks or not by that one.
  appCommands.setMainWindowDraft(appDraft(draft)).catch(() => undefined);
}

function appDraft(draft: DraftState): AppDraftState {
  switch (draft) {
    case "none":
      return "clear";
    case "unsaved":
      return "unsaved";
  }
}
