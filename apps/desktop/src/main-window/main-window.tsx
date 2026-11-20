import { Confirm, cn } from "@lifefs/ui";
import { useEffect, useMemo, useReducer, useState } from "react";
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
import { UndoDeleteProvider } from "./meetings/undo-delete";
import { PeopleScreen } from "./people/people-screen";
import { type ShellHolds, ShellHoldsContext } from "./shell-holds";
import { initialShell, type ShellModal, screenKey, step, type ViewArrival } from "./shell-state";
import { useAppViewRequests } from "./shown-view";
import { Sidebar, sections } from "./sidebar";
import { TodayScreen } from "./today/today-screen";
import { type MainView, type Navigation, NavigationContext } from "./view";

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
      return <CallScreen folderName={view.folderName} media={view.media} at={view.at} />;
  }
}

/** The shell's own controls. Each one changes state through a stable setter. */
interface ShellControls {
  readonly show: (view: MainView) => void;
  /** A request from the app or the window's URL, which may repeat the shown view. */
  readonly requestView: (view: MainView, arrival: ViewArrival) => void;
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
 * the palette, a dialog or the leave prompt holds the keys, the screen behind takes none.
 */
function useCommandKeys(modal: ShellModal): void {
  const commands = useCommandList();
  const holder = modal.holder;
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // A held key repeats; a toggle such as Cmd+K would flicker.
      if (event.repeat || !event.metaKey || event.altKey || event.ctrlKey || event.shiftKey) {
        return;
      }
      const key = event.key.toLowerCase();
      switch (holder) {
        case "none":
          break;
        case "palette":
          if (key !== PALETTE_KEY) return;
          break;
        case "dialog":
        case "leave_prompt":
          return;
      }
      const command = commands.find((known) => known.commandKey === key);
      if (command === undefined) return;
      event.preventDefault();
      command.run();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [commands, holder]);
}

/** The shell's state, its controls, and the holds screens report. */
function useShell(initialView: MainView) {
  const [state, dispatch] = useReducer(step, initialView, initialShell);
  // Draft holders register here; the shell reads them only when a page change is asked for.
  const [drafts] = useState(() => new Set<symbol>());
  const holds = useMemo(
    (): ShellHolds => ({
      openDialog: () => {
        dispatch({ type: "dialog_opened" });
        return () => {
          dispatch({ type: "dialog_closed" });
        };
      },
      holdDraft: () => {
        const token = Symbol("draft");
        drafts.add(token);
        return () => {
          drafts.delete(token);
        };
      },
    }),
    [drafts],
  );
  const controls = useMemo((): ShellControls => {
    const requestView = (view: MainView, arrival: ViewArrival) => {
      const draft = drafts.size === 0 ? "none" : "unsaved";
      dispatch({ type: "show_requested", view, arrival, draft });
    };
    return {
      show: (view) => {
        requestView(view, "owner");
      },
      requestView,
      toggleAsk: () => {
        dispatch({ type: "ask_toggled" });
      },
      togglePalette: () => {
        dispatch({ type: "palette_toggled" });
      },
    };
  }, [drafts]);
  const { view } = state;
  const navigation = useMemo(
    (): Navigation => ({ current: view, show: controls.show, toggleAsk: controls.toggleAsk }),
    [view, controls],
  );
  useAppViewRequests(controls.requestView);
  useCommands(useMemo(() => shellCommands(controls), [controls]));
  useCommandKeys(state.modal);
  return { state, dispatch, navigation, controls, holds };
}

/** Asked when a page change would drop an unsaved note draft. */
function LeavePrompt({
  modal,
  onLeave,
  onStay,
}: {
  readonly modal: ShellModal;
  readonly onLeave: () => void;
  readonly onStay: () => void;
}) {
  if (modal.holder !== "leave_prompt") return null;
  return (
    <Confirm
      open
      onOpenChange={(isOpen) => {
        if (!isOpen) onStay();
      }}
      title="Discard your note edits?"
      description="This meeting's note has edits you have not saved. Leaving the meeting drops them."
      action="Discard edits"
      tone="danger"
      onConfirm={onLeave}
    />
  );
}

function Shell({ initialView }: { readonly initialView: MainView }) {
  const { state, dispatch, navigation, controls, holds } = useShell(initialView);
  const { view, askPanel, modal } = state;
  return (
    <NavigationContext value={navigation}>
      <ShellHoldsContext value={holds}>
        <UndoDeleteProvider shownView={view.view}>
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
              onOpenPalette={controls.togglePalette}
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
                  dispatch({ type: "ask_closed" });
                }}
              />
            ) : null}
          </div>
          {modal.holder === "palette" ? (
            <CommandPalette
              onClose={() => {
                dispatch({ type: "palette_closed" });
              }}
            />
          ) : null}
          <LeavePrompt
            modal={modal}
            onLeave={() => {
              dispatch({ type: "leave_confirmed" });
            }}
            onStay={() => {
              dispatch({ type: "leave_cancelled" });
            }}
          />
        </UndoDeleteProvider>
      </ShellHoldsContext>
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
