// The view the main window shows, moved by the app while the window is open.
import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { commands as appCommands, events, type MainTarget } from "../gen/bindings";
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
      return { view: "call", folderName: target.folder_name, at: atPosition(target.at_ms) };
  }
}

/** Follows the app's requests to show a view while the window is already open. */
export function useShownView(initial: MainView): [MainView, (view: MainView) => void] {
  const [view, setView] = useState(initial);
  useEffect(() => {
    if (!isTauri()) return undefined;
    // The event can fire before this listener exists, so the target is read from the app: once
    // on mount and once per event. The event only says that a target waits.
    const showPending = (arrival: "mount" | "event") => {
      void appCommands
        .takePendingMainView()
        .catch(() => null)
        .then((target) => {
          if (target === null) return;
          const requested = viewOf(target);
          // The window's URL already opened this view; a second object would seek again.
          setView((shown) =>
            arrival === "mount" && JSON.stringify(shown) === JSON.stringify(requested)
              ? shown
              : requested,
          );
        });
    };
    const stop = events.showMainView.listen(() => {
      showPending("event");
    });
    showPending("mount");
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  return [view, setView];
}
