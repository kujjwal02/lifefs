import { cn } from "@lifefs/ui";
import { useEffect, useMemo, useState } from "react";
import { commands as appCommands } from "../gen/bindings";
import { CrashBoundary } from "../shell/crash-boundary";
import { AskPanel } from "./ask/ask-panel";
import { ChatSessionContext, createChatSession } from "./ask/chat-session";
import type { LibraryClient } from "./client/api";
import { LibraryClientContext } from "./client/queries";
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
import { useShownView } from "./shown-view";
import { type AskPanelState, Sidebar, sections } from "./sidebar";
import { TodayScreen } from "./today/today-screen";
import { type MainView, type Navigation, NavigationContext } from "./view";

/** The palette is one state, never two flags that disagree. */
type PaletteState = "closed" | "open";

function Screen({ view }: { readonly view: MainView }) {
  switch (view.view) {
    case "today":
      return <TodayScreen />;
    case "meetings":
      return <MeetingsScreen />;
    case "people":
      return <PeopleScreen />;
    case "meeting":
      // The boundary's key remounts the page for another meeting, so no playback state
      // crosses over.
      return <MeetingScreen meetingId={view.meetingId} at={view.at} />;
    case "call":
      return <CallScreen folderName={view.folderName} at={view.at} />;
  }
}

/** One key per screen. A new place in the same meeting keeps its page, so it seeks. */
function screenKey(view: MainView): string {
  switch (view.view) {
    case "today":
    case "meetings":
    case "people":
      return view.view;
    case "meeting":
      return `meeting:${view.meetingId}`;
    case "call":
      return `call:${view.folderName}`;
  }
}

/** The shell's own controls. Each one changes state through a stable setter. */
interface ShellControls {
  readonly show: (view: MainView) => void;
  readonly toggleAsk: () => void;
  readonly togglePalette: () => void;
}

/** The commands every screen has. They depend on stable setters only, so they never re-register. */
function shellCommands({ show, toggleAsk, togglePalette }: ShellControls): AppCommand[] {
  const go = sections.map(
    (section): AppCommand => ({
      id: `go.${section.view}`,
      title: section.title,
      group: "go",
      keywords: ["open", "show"],
      commandKey: section.commandKey,
      run: () => {
        show({ view: section.view });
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
      run: toggleAsk,
    },
    {
      id: "app.commands",
      title: "Show commands",
      group: "app",
      keywords: ["palette"],
      commandKey: "k",
      run: togglePalette,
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

/** The one key that works while the palette is open: Cmd+K closes it. */
const PALETTE_KEY = "k";

/**
 * Runs the command whose key is pressed with Cmd alone. One listener serves every screen. While
 * the palette is open, the screen behind it takes no keys.
 */
function useCommandKeys(palette: PaletteState): void {
  const commands = useCommandList();
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // A held key repeats; a toggle such as Cmd+K would flicker.
      if (event.repeat || !event.metaKey || event.altKey || event.ctrlKey || event.shiftKey) {
        return;
      }
      const key = event.key.toLowerCase();
      if (palette === "open" && key !== PALETTE_KEY) return;
      const command = commands.find((known) => known.commandKey === key);
      if (command === undefined) return;
      event.preventDefault();
      command.run();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [commands, palette]);
}

/** The shell's state: the shown view, the Ask panel, the palette, and the commands over them. */
function useShell(initialView: MainView) {
  const [view, setView] = useShownView(initialView);
  const [askPanel, setAskPanel] = useState<AskPanelState>("closed");
  const [palette, setPalette] = useState<PaletteState>("closed");
  const controls = useMemo(
    (): ShellControls => ({
      show: setView,
      toggleAsk: () => {
        setAskPanel((shown) => (shown === "open" ? "closed" : "open"));
      },
      togglePalette: () => {
        setPalette((shown) => (shown === "open" ? "closed" : "open"));
      },
    }),
    [setView],
  );
  const navigation = useMemo(
    (): Navigation => ({ current: view, show: controls.show, toggleAsk: controls.toggleAsk }),
    [view, controls],
  );
  useCommands(useMemo(() => shellCommands(controls), [controls]));
  useCommandKeys(palette);
  return { view, navigation, controls, askPanel, setAskPanel, palette, setPalette };
}

function Shell({ initialView }: { readonly initialView: MainView }) {
  const { view, navigation, controls, askPanel, setAskPanel, palette, setPalette } =
    useShell(initialView);
  return (
    <NavigationContext value={navigation}>
      <div
        className={cn(
          "grid h-dvh overflow-hidden bg-ground text-body text-ink",
          askPanel === "open" ? "grid-cols-shell-ask" : "grid-cols-shell",
        )}
      >
        <Sidebar
          current={view}
          askPanel={askPanel}
          onShow={controls.show}
          onToggleAsk={controls.toggleAsk}
          onOpenPalette={() => {
            setPalette("open");
          }}
        />
        <main className="min-h-0 min-w-0 overflow-hidden">
          {/* A new screen is a new boundary, so leaving a crashed screen clears the crash. */}
          <CrashBoundary key={screenKey(view)} subject="This screen">
            <Screen view={view} />
          </CrashBoundary>
        </main>
        {/* The chat lives in the window, so closing the panel keeps the conversation. */}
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
export function MainWindow({
  initialView,
  library,
}: {
  readonly initialView: MainView;
  readonly library: LibraryClient;
}) {
  const [registry] = useState(createCommandRegistry);
  const [chat] = useState(() => createChatSession(library));
  return (
    <LibraryClientContext value={library}>
      <ChatSessionContext value={chat}>
        <CommandRegistryContext value={registry}>
          <Shell initialView={initialView} />
        </CommandRegistryContext>
      </ChatSessionContext>
    </LibraryClientContext>
  );
}
