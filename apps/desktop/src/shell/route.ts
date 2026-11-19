// Which page a window shows. The Rust side opens every window on `index.html?window=<label>`.
import type { WindowKind } from "@lifefs/ui";
import type { SettingsPane } from "../gen/bindings";
import { type MainView, mainViewFrom } from "../main-window/view";

export type Route =
  | { readonly window: "tray" }
  | { readonly window: "settings"; readonly pane: SettingsPane }
  | { readonly window: "inspector"; readonly jobId: string | null }
  | { readonly window: "main"; readonly view: MainView };

const settingsPanes: readonly SettingsPane[] = ["general", "sources", "permissions", "speech"];
const windows: readonly Route["window"][] = ["tray", "settings", "inspector", "main"];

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
    case "tray":
      return { window: "tray" };
    case "settings":
      return { window: "settings", pane: paneFrom(params) };
    case "inspector":
      return { window: "inspector", jobId: params.get("job") };
    case "main":
      return { window: "main", view: mainViewFrom(params) };
  }
}

export function windowKind(route: Route): WindowKind {
  switch (route.window) {
    case "tray":
      return "tray";
    case "settings":
    case "inspector":
    case "main":
      return "main";
  }
}
