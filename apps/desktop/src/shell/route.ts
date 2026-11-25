// Which page a window shows. The Rust side opens every window on `index.html?window=<label>`.
import type { SettingsPane } from "../gen/bindings";
import { type MainView, mainViewFrom } from "../main-window/view";

export type Route =
  | { readonly window: "settings"; readonly pane: SettingsPane }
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
const windows: readonly Route["window"][] = ["settings", "inspector", "main"];

function paneFrom(params: URLSearchParams): SettingsPane {
  const requested = params.get("pane") ?? "general";
  const pane = settingsPanes.find((known) => known === requested);
  if (pane === undefined) {
    throw new Error(`pane: "${requested}" is not one of ${settingsPanes.join(", ")}`);
  }
  return pane;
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
    case "settings":
      return { window: "settings", pane: paneFrom(params) };
    case "inspector":
      return { window: "inspector", jobId: params.get("job") };
    case "main":
      return { window: "main", view: mainViewFrom(params) };
  }
}
