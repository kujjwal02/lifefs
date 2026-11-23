import { cn } from "@lifefs/ui";
import {
  IconAdjustmentsHorizontal,
  IconMicrophone,
  IconPlugConnected,
  IconShieldCheck,
} from "@tabler/icons-react";
import { isTauri } from "@tauri-apps/api/core";
import { type ReactNode, useEffect, useState } from "react";
import { events, type SettingsPane } from "../gen/bindings";
import { GeneralPane } from "./general-pane";
import { PermissionsPane } from "./permissions-pane";
import { SourcesPane } from "./sources-pane";
import { LocalModelsPane } from "./local-models-pane";

const panes = [
  { pane: "general", title: "General", icon: <IconAdjustmentsHorizontal size={16} aria-hidden /> },
  { pane: "sources", title: "Sources", icon: <IconPlugConnected size={16} aria-hidden /> },
  { pane: "permissions", title: "Permissions", icon: <IconShieldCheck size={16} aria-hidden /> },
  { pane: "local-models", title: "Local models", icon: <IconMicrophone size={16} aria-hidden /> },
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
    // ⌘1 to ⌘4 pick a pane, as in macOS's own Settings windows.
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
    case "general":
      return <GeneralPane />;
    case "sources":
      return <SourcesPane />;
    case "permissions":
      return <PermissionsPane />;
    case "local-models":
      return <LocalModelsPane />;
  }
}

/** Settings: a sidebar of panes and the chosen pane. */
export function SettingsWindow({ initialPane }: { readonly initialPane: SettingsPane }) {
  const [pane, setPane] = usePane(initialPane);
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
