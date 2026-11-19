// Which screen the main window shows. The Rust side opens the window on a view and sends
// `ShowMainView` to move an open window; both use the names below.
import { createContext, useContext } from "react";

/** A meeting is named by its id, or by its call folder when a media link opened the window. */
export type MainView =
  | { readonly view: "today" }
  | { readonly view: "meetings" }
  | { readonly view: "people" }
  | { readonly view: "meeting"; readonly meetingId: string; readonly atMs: number }
  | { readonly view: "call"; readonly folderName: string; readonly atMs: number };

export type MainViewName = MainView["view"];

export const mainViewNames: readonly MainViewName[] = [
  "today",
  "meetings",
  "people",
  "meeting",
  "call",
];

function offsetMs(params: URLSearchParams): number {
  const at = Number(params.get("at") ?? "0");
  return Number.isFinite(at) && at >= 0 ? Math.floor(at) : 0;
}

function required(params: URLSearchParams, name: string): string {
  const value = params.get(name);
  if (value === null || value === "") throw new Error(`${name}: the main window needs it`);
  return value;
}

/** Reads the view from the window's query string. An unknown view fails loudly. */
export function mainViewFrom(params: URLSearchParams): MainView {
  const requested = params.get("view") ?? "today";
  const view = mainViewNames.find((known) => known === requested);
  if (view === undefined) {
    throw new Error(`view: "${requested}" is not one of ${mainViewNames.join(", ")}`);
  }
  switch (view) {
    case "today":
    case "meetings":
    case "people":
      return { view };
    case "meeting":
      return { view, meetingId: required(params, "meeting"), atMs: offsetMs(params) };
    case "call":
      return { view, folderName: required(params, "folder"), atMs: offsetMs(params) };
  }
}

export interface Navigation {
  readonly current: MainView;
  readonly show: (view: MainView) => void;
  /** Opens or closes the Ask panel beside the current screen. */
  readonly toggleAsk: () => void;
}

export const NavigationContext = createContext<Navigation | null>(null);

export function useNavigation(): Navigation {
  const navigation = useContext(NavigationContext);
  if (navigation === null) throw new Error("NavigationContext: render inside the main window");
  return navigation;
}

/** The view that opens a meeting at the start of its recording. */
export function meetingView(meetingId: string, atMs = 0): MainView {
  return { view: "meeting", meetingId, atMs };
}
