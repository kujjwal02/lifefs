// Whether a note draft in the main window would be lost on close, which the app asks about
// before a close or a Quit. The command is granted to the main window only. Outside the app
// there is no close to hold.
import { isTauri } from "@tauri-apps/api/core";
import { commands as appCommands, type DraftState as AppDraftState } from "../gen/bindings";
import type { DraftState } from "./shell-state";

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
