// Which page a window shows. The Rust side opens every window on `index.html?window=<label>`.
import type { SettingsPane, SettingsRow } from "../gen/bindings";
import { type MainView, mainViewFrom } from "../main-window/view";

export type Route =
  | { readonly window: "settings"; readonly pane: SettingsPane; readonly row: SettingsRow | null }
  | { readonly window: "inspector"; readonly jobId: string | null }
  | { readonly window: "main"; readonly view: MainView };

/** Every Settings pane, as the Rust `SettingsPane` names them. */
export const settingsPanes: readonly SettingsPane[] = [
  "setup",
  "accounts",
  "recording",
  "notes",
  "storage",
  "general",
  "advanced",
];
/** Every row the app opens Settings at, as the Rust `SettingsRow` names them. */
const settingsRows: readonly SettingsRow[] = [
  "call-audio",
  "meet",
  "slack-huddle",
  "speech-model",
  "chrome-extension",
  "google",
  "notes-ai",
  "server",
];
const windows: readonly Route["window"][] = ["settings", "inspector", "main"];

function paneFrom(params: URLSearchParams): SettingsPane {
  const requested = params.get("pane") ?? "general";
  const pane = settingsPanes.find((known) => known === requested);
  if (pane === undefined) {
    throw new Error(`pane: "${requested}" is not one of ${settingsPanes.join(", ")}`);
  }
  return pane;
}

/** The pane that renders a row's anchor, as the Rust `SettingsRow::pane` maps it. */
function paneOfRow(row: SettingsRow): SettingsPane {
  switch (row) {
    case "call-audio":
    case "meet":
    case "slack-huddle":
    case "speech-model":
    case "chrome-extension":
      return "recording";
    case "google":
      return "accounts";
    case "notes-ai":
      return "notes";
    case "server":
      return "advanced";
  }
}

/** The row to scroll to. No `row` shows the pane's top. */
function rowFrom(params: URLSearchParams): SettingsRow | null {
  const requested = params.get("row");
  if (requested === null) return null;
  const row = settingsRows.find((known) => known === requested);
  if (row === undefined) {
    throw new Error(`row: "${requested}" is not one of ${settingsRows.join(", ")}`);
  }
  return row;
}

/** Reads the route from the query string. An unknown window fails loudly. */
export function routeFrom(query: string): Route {
  const params = new URLSearchParams(query);
  const requested = params.get("window");
  const window = windows.find((known) => known === requested);
  if (window === undefined) {
    throw new Error(`window: "${String(requested)}" is not one of ${windows.join(", ")}`);
  }
  switch (window) {
    case "settings": {
      // A row names its own pane, so a request that pairs a row with another pane still lands.
      const row = rowFrom(params);
      return {
        window: "settings",
        pane: row === null ? paneFrom(params) : paneOfRow(row),
        row,
      };
    }
    case "inspector":
      return { window: "inspector", jobId: params.get("job") };
    case "main":
      return { window: "main", view: mainViewFrom(params) };
  }
}
