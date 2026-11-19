import { cn, Kbd } from "@lifefs/ui";
import {
  IconCalendarEvent,
  IconMessageCircle,
  IconNotes,
  IconSearch,
  IconUsers,
} from "@tabler/icons-react";
import { isTauri } from "@tauri-apps/api/core";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { commands as appCommands, events, type MainTarget } from "../gen/bindings";
import { AskPanel } from "./ask/ask-panel";
import { LibraryProvider } from "./client/provider";
import { CommandPalette } from "./command-palette";
import {
  type AppCommand,
  CommandRegistryContext,
  createCommandRegistry,
  useCommandList,
  useCommands,
} from "./commands";
import { CallScreen, MeetingScreen } from "./meeting/meeting-screen";
import { MeetingsScreen } from "./meetings/meetings-screen";
import { PeopleScreen } from "./people/people-screen";
import { TodayScreen } from "./today/today-screen";
import { type MainView, type Navigation, NavigationContext } from "./view";

/** The side panel and the palette: at most one overlay state each, never two flags that disagree. */
type AskPanelState = "closed" | "open";
type PaletteState = "closed" | "open";

function viewOf(target: MainTarget): MainView {
  switch (target.view) {
    case "today":
    case "meetings":
    case "people":
      return { view: target.view };
    case "meeting":
      return { view: "meeting", meetingId: target.meeting_id, atMs: target.at_ms };
    case "call":
      return { view: "call", folderName: target.folder_name, atMs: target.at_ms };
  }
}

/** Follows the app's requests to show a view while the window is already open. */
function useShownView(initial: MainView): [MainView, (view: MainView) => void] {
  const [view, setView] = useState(initial);
  useEffect(() => {
    if (!isTauri()) return undefined;
    const stop = events.showMainView.listen(({ payload }) => {
      setView(viewOf(payload.target));
    });
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  return [view, setView];
}

const sections = [
  { view: "today", title: "Today", commandKey: "1", icon: <IconCalendarEvent size={16} aria-hidden /> },
  { view: "meetings", title: "Meetings", commandKey: "2", icon: <IconNotes size={16} aria-hidden /> },
  { view: "people", title: "People", commandKey: "3", icon: <IconUsers size={16} aria-hidden /> },
] as const satisfies readonly {
  view: MainView["view"];
  title: string;
  commandKey: string;
  icon: ReactNode;
}[];

/** The section a view belongs to, for the sidebar highlight. A meeting sits under Meetings. */
function sectionOf(view: MainView): (typeof sections)[number]["view"] {
  switch (view.view) {
    case "today":
    case "people":
      return view.view;
    case "meetings":
    case "meeting":
    case "call":
      return "meetings";
  }
}

function Screen({ view }: { readonly view: MainView }) {
  switch (view.view) {
    case "today":
      return <TodayScreen />;
    case "meetings":
      return <MeetingsScreen />;
    case "people":
      return <PeopleScreen />;
    case "meeting":
      // The key remounts the page for another meeting, so no playback state crosses over.
      return <MeetingScreen key={view.meetingId} meetingId={view.meetingId} opening={view} />;
    case "call":
      return <CallScreen key={view.folderName} folderName={view.folderName} opening={view} />;
  }
}

const navButtonClass =
  "flex h-8 items-center gap-2 rounded-sm px-2 text-left text-muted transition-colors duration-(--duration-press) hover:bg-tint-strong hover:text-ink";
const navCurrentClass =
  "bg-accent-soft font-semibold text-accent hover:bg-accent-soft hover:text-accent";

function Sidebar({
  navigation,
  askPanel,
  onOpenPalette,
}: {
  readonly navigation: Navigation;
  readonly askPanel: AskPanelState;
  readonly onOpenPalette: () => void;
}) {
  const current = sectionOf(navigation.current);
  return (
    <nav
      aria-label="lifefs"
      className="flex flex-col gap-0.5 border-r border-line bg-subtle/60 px-2 pt-10 pb-3"
    >
      <button type="button" onClick={onOpenPalette} className={cn(navButtonClass, "mb-2 bg-tint")}>
        <IconSearch size={16} aria-hidden />
        <span className="flex-1">Commands</span>
        <Kbd>⌘K</Kbd>
      </button>
      {sections.map((section) => (
        <button
          key={section.view}
          type="button"
          aria-current={section.view === current ? "page" : undefined}
          onClick={() => {
            navigation.show({ view: section.view });
          }}
          className={cn(navButtonClass, section.view === current && navCurrentClass)}
        >
          {section.icon}
          {section.title}
        </button>
      ))}
      <div className="flex-1" />
      <button
        type="button"
        aria-pressed={askPanel === "open"}
        onClick={navigation.toggleAsk}
        className={cn(navButtonClass, askPanel === "open" && navCurrentClass)}
      >
        <IconMessageCircle size={16} aria-hidden />
        <span className="flex-1">Ask</span>
        <Kbd>⌘J</Kbd>
      </button>
    </nav>
  );
}

function shellCommands(navigation: Navigation, openPalette: () => void): AppCommand[] {
  const go = sections.map(
    (section): AppCommand => ({
      id: `go.${section.view}`,
      title: section.title,
      group: "go",
      keywords: ["open", "show"],
      commandKey: section.commandKey,
      run: () => {
        navigation.show({ view: section.view });
      },
    }),
  );
  return [
    ...go,
    {
      id: "ask.toggle",
      title: "Ask about your meetings",
      group: "ask",
      keywords: ["chat", "question", "panel"],
      commandKey: "j",
      run: navigation.toggleAsk,
    },
    {
      id: "app.commands",
      title: "Show commands",
      group: "app",
      keywords: ["palette"],
      commandKey: "k",
      run: openPalette,
    },
    {
      id: "app.settings",
      title: "Settings",
      group: "app",
      keywords: ["preferences"],
      commandKey: ",",
      run: () => void appCommands.openSettings("general"),
    },
  ];
}

/** Runs the command whose key is pressed with Cmd. One listener serves every screen. */
function useCommandKeys(): void {
  const commands = useCommandList();
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!event.metaKey || event.altKey || event.ctrlKey) return;
      const command = commands.find((known) => known.commandKey === event.key.toLowerCase());
      if (command === undefined) return;
      event.preventDefault();
      command.run();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [commands]);
}

/** The shell's state: the shown view, the Ask panel, the palette, and the commands over them. */
function useShell(initialView: MainView) {
  const [view, setView] = useShownView(initialView);
  const [askPanel, setAskPanel] = useState<AskPanelState>("closed");
  const [palette, setPalette] = useState<PaletteState>("closed");
  const navigation = useMemo(
    (): Navigation => ({
      current: view,
      show: setView,
      toggleAsk: () => {
        setAskPanel((shown) => (shown === "open" ? "closed" : "open"));
      },
    }),
    [view, setView],
  );
  const registered = useMemo(
    () =>
      shellCommands(navigation, () => {
        setPalette("open");
      }),
    [navigation],
  );
  useCommands(registered);
  useCommandKeys();
  return { view, navigation, askPanel, setAskPanel, palette, setPalette };
}

function Shell({ initialView }: { readonly initialView: MainView }) {
  const { view, navigation, askPanel, setAskPanel, palette, setPalette } = useShell(initialView);
  return (
    <NavigationContext value={navigation}>
      <div
        className={cn(
          "grid h-dvh overflow-hidden bg-ground text-body text-ink",
          askPanel === "open"
            ? "grid-cols-[180px_minmax(0,1fr)_380px]"
            : "grid-cols-[180px_minmax(0,1fr)]",
        )}
      >
        <Sidebar
          navigation={navigation}
          askPanel={askPanel}
          onOpenPalette={() => {
            setPalette("open");
          }}
        />
        <main className="min-h-0 min-w-0 overflow-hidden">
          <Screen view={view} />
        </main>
        {/* The panel stays mounted only while open: closing it ends its chat. */}
        {askPanel === "open" ? (
          <AskPanel
            onClose={() => {
              setAskPanel("closed");
            }}
          />
        ) : null}
      </div>
      {palette === "open" ? (
        <CommandPalette
          onClose={() => {
            setPalette("closed");
          }}
        />
      ) : null}
    </NavigationContext>
  );
}

/** The main window: Today, meetings, a meeting page, People, the Ask panel and Cmd+K. */
export function MainWindow({ initialView }: { readonly initialView: MainView }) {
  const [registry] = useState(createCommandRegistry);
  return (
    <LibraryProvider>
      <CommandRegistryContext value={registry}>
        <Shell initialView={initialView} />
      </CommandRegistryContext>
    </LibraryProvider>
  );
}
