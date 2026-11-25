import { cn } from "@lifefs/ui";
import {
  IconAdjustmentsHorizontal,
  IconChecklist,
  IconDatabase,
  IconMicrophone,
  IconNotes,
  IconServer,
  IconUserCircle,
} from "@tabler/icons-react";
import { isTauri } from "@tauri-apps/api/core";
import { type ReactNode, useEffect, useState } from "react";
import { events, type SettingsPane } from "../gen/bindings";
import { AccountsPane } from "./accounts-pane";
import { AdvancedPane } from "./advanced-pane";
import { GeneralPane } from "./general-pane";
import { NotesPane } from "./notes-pane";
import { usePanesNeedingYou } from "./panes-needing-you";
import { RecordingPane } from "./recording-pane";
import { SetupPane } from "./setup-pane";
import { StoragePane } from "./storage-pane";

const icon = { size: 16, "aria-hidden": true } as const;

/** The nav, in order. ⌘1 to ⌘7 follow it. */
const panes = [
  { pane: "accounts", title: "Accounts", icon: <IconUserCircle {...icon} /> },
  { pane: "recording", title: "Recording", icon: <IconMicrophone {...icon} /> },
  { pane: "notes", title: "Notes", icon: <IconNotes {...icon} /> },
  { pane: "storage", title: "Storage", icon: <IconDatabase {...icon} /> },
  { pane: "general", title: "General", icon: <IconAdjustmentsHorizontal {...icon} /> },
  { pane: "advanced", title: "Advanced", icon: <IconServer {...icon} /> },
  { pane: "setup", title: "Setup", icon: <IconChecklist {...icon} /> },
] as const satisfies readonly { pane: SettingsPane; title: string; icon: ReactNode }[];

/** Follows the tray's requests to show a pane while the window is already open. */
function usePane(initial: SettingsPane): [SettingsPane, (pane: SettingsPane) => void] {
  const [pane, setPane] = useState(initial);
  useEffect(() => {
    if (!isTauri()) return undefined;
    const stop = events.showSettingsPane.listen(({ payload }) => {
      setPane(payload.pane);
    });
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  useEffect(() => {
    // ⌘1 to ⌘7 pick a pane, as in macOS's own Settings windows.
    const onKey = (event: KeyboardEvent) => {
      const picked = event.metaKey ? panes[Number(event.key) - 1] : undefined;
      if (picked !== undefined) setPane(picked.pane);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, []);
  return [pane, setPane];
}

function PaneView({ pane }: { readonly pane: SettingsPane }) {
  switch (pane) {
    case "setup":
      return <SetupPane />;
    case "accounts":
      return <AccountsPane />;
    case "recording":
      return <RecordingPane />;
    case "notes":
      return <NotesPane />;
    case "storage":
      return <StoragePane />;
    case "general":
      return <GeneralPane />;
    case "advanced":
      return <AdvancedPane />;
  }
}

/** A dot after the title of a pane that holds a row needing the user. Its text names it for VoiceOver. */
function NeedsYouDot() {
  return (
    <span className="ml-auto flex items-center">
      <span aria-hidden className="size-1.5 rounded-full bg-warning" />
      <span className="sr-only">, needs you</span>
    </span>
  );
}

/** Settings: a sidebar of panes and the chosen pane. */
export function SettingsWindow({ initialPane }: { readonly initialPane: SettingsPane }) {
  const [pane, setPane] = usePane(initialPane);
  const needingYou = usePanesNeedingYou();
  return (
    <div className="grid h-dvh grid-cols-[180px_minmax(0,1fr)] overflow-hidden bg-ground text-body text-ink">
      <nav
        aria-label="Settings"
        className="flex flex-col gap-0.5 border-r border-line bg-subtle/60 px-2 py-3"
      >
        {panes.map((entry) => (
          <button
            key={entry.pane}
            type="button"
            aria-current={entry.pane === pane ? "page" : undefined}
            onClick={() => {
              setPane(entry.pane);
            }}
            className={cn(
              "flex h-8 items-center gap-2 rounded-sm px-2 text-left text-muted transition-colors duration-(--duration-press) hover:bg-tint-strong hover:text-ink",
              entry.pane === pane &&
                "bg-accent-soft font-semibold text-accent hover:bg-accent-soft hover:text-accent",
            )}
          >
            {entry.icon}
            {entry.title}
            {needingYou.has(entry.pane) ? <NeedsYouDot /> : null}
          </button>
        ))}
      </nav>
      <main className="overflow-y-auto px-6 py-5">
        <div className="max-w-panel">
          <PaneView pane={pane} />
        </div>
      </main>
    </div>
  );
}
