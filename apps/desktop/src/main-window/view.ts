// Which screen the main window shows. The Rust side opens the window on a view and sends
// `ShowMainView` to move an open window; both use the names below.
import { createContext, useContext } from "react";
import type { PlayedMedia, StemSide } from "../gen/bindings";

/**
 * Where a meeting opens: at a position on the recording, or at a transcript line, which the
 * meeting page resolves once its transcript is read. Each navigation makes a new object, so the
 * page can tell a second request for the same place from the one it served.
 */
export type MeetingAt =
  | { readonly kind: "position"; readonly atMs: number }
  | { readonly kind: "line"; readonly seq: number };

/**
 * A meeting is named by its id, or by its call folder when a media link opened the window. The
 * link also names the file to play.
 */
export type MainView =
  | { readonly view: "today" }
  | { readonly view: "meetings" }
  | { readonly view: "people" }
  | { readonly view: "meeting"; readonly meetingId: string; readonly at: MeetingAt }
  | {
      readonly view: "call";
      readonly folderName: string;
      readonly media: PlayedMedia;
      readonly at: MeetingAt;
    };

type MainViewName = MainView["view"];

const mainViewNames: readonly MainViewName[] = ["today", "meetings", "people", "meeting", "call"];

export function atPosition(atMs: number): MeetingAt {
  return { kind: "position", atMs };
}

function atFrom(params: URLSearchParams): MeetingAt {
  const atMs = Number(params.get("at") ?? "0");
  return atPosition(Number.isFinite(atMs) && atMs >= 0 ? Math.floor(atMs) : 0);
}

function required(params: URLSearchParams, name: string): string {
  const value = params.get(name);
  if (value === null || value === "") throw new Error(`${name}: the main window needs it`);
  return value;
}

const stemSides: readonly StemSide[] = ["local", "remote"];
const mediaFiles: readonly PlayedMedia["file"][] = ["video", "folder", "stem"];

/** `media=video`, `media=folder`, or `media=stem&segment=<n>&side=local|remote`. */
function mediaFrom(params: URLSearchParams): PlayedMedia {
  const requestedFile = required(params, "media");
  const file = mediaFiles.find((known) => known === requestedFile);
  if (file === undefined) {
    throw new Error(`media: "${requestedFile}" is not one of ${mediaFiles.join(", ")}`);
  }
  switch (file) {
    case "video":
    case "folder":
      return { file };
    case "stem": {
      const segment = Number(required(params, "segment"));
      if (!Number.isSafeInteger(segment) || segment < 1) {
        throw new Error(
          `segment: "${String(params.get("segment"))}" is not a segment number; segments count from 1`,
        );
      }
      const requested = required(params, "side");
      const side = stemSides.find((known) => known === requested);
      if (side === undefined) {
        throw new Error(`side: "${requested}" is not one of ${stemSides.join(", ")}`);
      }
      return { file, segment, side };
    }
  }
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
      return { view, meetingId: required(params, "meeting"), at: atFrom(params) };
    case "call":
      return {
        view,
        folderName: required(params, "folder"),
        media: mediaFrom(params),
        at: atFrom(params),
      };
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
export function meetingView(meetingId: string): MainView {
  return { view: "meeting", meetingId, at: atPosition(0) };
}

/** The view that opens a meeting at one transcript line, as a citation does. */
export function meetingLineView(meetingId: string, seq: number): MainView {
  return { view: "meeting", meetingId, at: { kind: "line", seq } };
}
