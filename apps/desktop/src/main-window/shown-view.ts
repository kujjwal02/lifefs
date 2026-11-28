// The views the app asks the open main window to show, as a tray row or a media link does.
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { commands as appCommands, events, type MainTarget } from "../gen/bindings";
import { reportFailure } from "../shell/webview-failure";
import type { ViewArrival } from "./shell-state";
import { atPosition, type MainView } from "./view";

function viewOf(target: MainTarget): MainView {
  switch (target.view) {
    case "today":
    case "meetings":
    case "people":
      return { view: target.view };
    case "meeting":
      return { view: "meeting", meetingId: target.meeting_id, at: atPosition(target.at_ms) };
    case "call":
      return {
        view: "call",
        folderName: target.folder_name,
        media: target.media,
        at: atPosition(target.at_ms),
      };
  }
}

/**
 * Hands each view the app asks for to `request`. Pass a stable function: a new one each render
 * listens again each render.
 */
export function useAppViewRequests(
  request: (view: MainView, arrival: Exclude<ViewArrival, "owner">) => void,
): void {
  useEffect(() => {
    if (!isTauri()) return undefined;
    // The event can fire before this listener exists, so the target is read from the app: once
    // on mount and once per event. The event only says that a target waits.
    const showPending = (arrival: "app_mount" | "app_event") => {
      void appCommands
        .takePendingMainView()
        .catch(() => {
          reportFailure("pending_view_unread");
          return null;
        })
        .then((target) => {
          if (target !== null) request(viewOf(target), arrival);
        });
    };
    const stop = events.showMainView.listen(() => {
      showPending("app_event");
    });
    showPending("app_mount");
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, [request]);
}
