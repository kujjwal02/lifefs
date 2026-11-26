import { cn } from "@lifefs/ui";
import {
  IconAdjustmentsHorizontal,
  IconAlertTriangle,
  IconChecklist,
  IconDatabase,
  IconMicrophone,
  IconNotes,
  IconServer,
  IconUserCircle,
} from "@tabler/icons-react";
import { isTauri } from "@tauri-apps/api/core";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { events, type SettingsPane, type SettingsRow } from "../gen/bindings";
import { useRefreshSetupOnFocus, useSetupChecklist } from "../setup/query";
import { AccountsPane } from "./accounts-pane";
import { AdvancedPane } from "./advanced-pane";
import { GeneralPane } from "./general-pane";
import { NotesPane } from "./notes-pane";
import { useRefreshPermissionsOnFocus } from "./permissions-query";
import { usePanesNeedingYou } from "./panes-needing-you";
import { RecordingPane } from "./recording-pane";
import { RequestedRowProvider, type RowRequest } from "./row-anchor";
import { SetupPane } from "./setup-pane";
import { StoragePane } from "./storage-pane";

const icon = { size: 16, "aria-hidden": true } as const;

interface NavEntry {
  readonly pane: SettingsPane;
  readonly title: string;
  readonly icon: ReactNode;
}

const setupEntry: NavEntry = {
  pane: "setup",
  title: "Setup",
  icon: <IconChecklist {...icon} />,
};

const otherEntries: readonly NavEntry[] = [
  { pane: "accounts", title: "Accounts", icon: <IconUserCircle {...icon} /> },
  { pane: "recording", title: "Recording", icon: <IconMicrophone {...icon} /> },
  { pane: "notes", title: "Notes", icon: <IconNotes {...icon} /> },
  { pane: "storage", title: "Storage", icon: <IconDatabase {...icon} /> },
  { pane: "general", title: "General", icon: <IconAdjustmentsHorizontal {...icon} /> },
  { pane: "advanced", title: "Advanced", icon: <IconServer {...icon} /> },
];

/**
 * The nav, in order. Setup leads until every required step is done, then moves to the bottom.
 * The order is derived on each read, so a revoked grant brings Setup back up.
 */
function useNavEntries(): readonly NavEntry[] {
  const setup = useSetupChecklist();
  const isSetupComplete = setup.state === "read" && setup.progress.isComplete;
  return useMemo(
    () => (isSetupComplete ? [...otherEntries, setupEntry] : [setupEntry, ...otherEntries]),
    [isSetupComplete],
  );
}

/** ⌘1 to ⌘7 pick these panes. The order is fixed, so a shortcut never moves with the nav. */
const shortcutPanes: readonly SettingsPane[] = [
  setupEntry.pane,
  ...otherEntries.map((entry) => entry.pane),
];

interface ShownPlace {
  readonly pane: SettingsPane;
  readonly requested: RowRequest | null;
}

/** Follows the tray's requests to show a pane or a row while the window is already open. */
function usePlace(
  initialPane: SettingsPane,
  initialRow: SettingsRow | null,
): [ShownPlace, (pane: SettingsPane) => void] {
  const [place, setPlace] = useState<ShownPlace>({
    pane: initialPane,
    requested: initialRow === null ? null : { row: initialRow, seq: 0 },
  });
  const showPane = (pane: SettingsPane) => {
    setPlace({ pane, requested: null });
  };
  useEffect(() => {
    if (!isTauri()) return undefined;
    const stop = events.showSettingsPane.listen(({ payload }) => {
      setPlace((shown) => ({
        pane: payload.pane,
        requested:
          payload.row === null ? null : { row: payload.row, seq: (shown.requested?.seq ?? 0) + 1 },
      }));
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
      const picked = event.metaKey ? shortcutPanes[Number(event.key) - 1] : undefined;
      if (picked !== undefined) setPlace({ pane: picked, requested: null });
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, []);
  return [place, showPane];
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

/** A warning glyph after the title of a pane that holds a row needing the user. The shape, not only the colour, says so; its text names it for VoiceOver. */
function NeedsYouMark() {
  return (
    <span className="ml-auto flex items-center">
      <IconAlertTriangle aria-hidden size={14} className="text-warning" />
      <span className="sr-only">, needs you</span>
    </span>
  );
}

/** Settings: a sidebar of panes and the chosen pane. */
export function SettingsWindow({
  initialPane,
  initialRow,
}: {
  readonly initialPane: SettingsPane;
  readonly initialRow: SettingsRow | null;
}) {
  useRefreshSetupOnFocus();
  useRefreshPermissionsOnFocus();
  const entries = useNavEntries();
  const [place, showPane] = usePlace(initialPane, initialRow);
  const needingYou = usePanesNeedingYou();
  return (
    <div className="grid h-dvh grid-cols-[180px_minmax(0,1fr)] overflow-hidden bg-ground text-body text-ink">
      <nav
        aria-label="Settings"
        className="flex flex-col gap-0.5 border-r border-line bg-subtle/60 px-2 py-3"
      >
        {entries.map((entry) => (
          <button
            key={entry.pane}
            type="button"
            aria-current={entry.pane === place.pane ? "page" : undefined}
            onClick={() => {
              showPane(entry.pane);
            }}
            className={cn(
              "flex h-8 items-center gap-2 rounded-sm px-2 text-left text-muted transition-colors duration-(--duration-press) hover:bg-tint-strong hover:text-ink",
              entry.pane === place.pane &&
                "bg-accent-soft font-semibold text-accent hover:bg-accent-soft hover:text-accent",
            )}
          >
            {entry.icon}
            {entry.title}
            {needingYou.has(entry.pane) ? <NeedsYouMark /> : null}
          </button>
        ))}
      </nav>
      <main className="overflow-y-auto px-6 py-5">
        <div className="max-w-panel">
          <RequestedRowProvider value={place.requested}>
            <PaneView pane={place.pane} />
          </RequestedRowProvider>
        </div>
      </main>
    </div>
  );
}
