// Switches the Settings window to another pane from a row's fix button.
import { isTauri } from "@tauri-apps/api/core";
import { commands, type SettingsPane } from "../gen/bindings";

/** Opens `pane`. Outside the app there is no window to switch, so the call does nothing. */
export function openSettingsPane(pane: SettingsPane): Promise<void> {
  return isTauri() ? commands.openSettings(pane) : Promise.resolve();
}
