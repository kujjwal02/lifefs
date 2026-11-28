import { Confirm, cn } from "@lifefs/ui";
import { useEffect, useMemo, useReducer, useState } from "react";
import { commands as appCommands } from "../gen/bindings";
import { CrashBoundary } from "../shell/crash-boundary";
import { reportCrash } from "../shell/webview-failure";
import { reportDraft } from "./draft-report";
import { AskPanel } from "./ask/ask-panel";
import { ChatSessionContext, createChatSession } from "./ask/chat-session";
import type { LibraryClient } from "./client/api";
import { LibraryClientContext } from "./client/queries";
import { CommandPalette } from "./command-palette";
import {
  type AppCommand,
  CommandRegistryContext,
  useCommandKeys,
  createCommandRegistry,
  useCommands,
} from "./commands";
import { CallScreen, MeetingScreen } from "./meeting/meeting-screen";
import { MeetingsScreen } from "./meetings/meetings-screen";
import { type UndoDelete, UndoDeleteContext } from "./meetings/undo-delete";
import { PeopleScreen } from "./people/people-screen";
import { type ShellHolds, ShellHoldsContext } from "./shell-holds";
import {
  initialShell,
  keyAccess,
  type ShellModal,
  screenKey,
  step,
  type ViewArrival,
} from "./shell-state";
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

/** Tells the app whether a close would drop a draft. */
function useDraftReport(drafts: number) {
  const draft = drafts > 0 ? "unsaved" : "none";
  // On mount too, so a reloaded page clears a draft the app still holds from before.
  useEffect(() => {
    reportDraft(draft);
  }, [draft]);
}

/** The shell's state, its controls, and the holds screens report. */
function useShell(initialView: MainView) {
  const [state, dispatch] = useReducer(step, initialView, initialShell);
  const holds = useMemo(
    (): ShellHolds => ({
      openDialog: () => {
        dispatch({ type: "dialog_opened" });
        return () => {
          dispatch({ type: "dialog_closed" });
        };
      },
      holdDraft: () => {
        dispatch({ type: "draft_held" });
        return () => {
          dispatch({ type: "draft_released" });
        };
      },
    }),
    [],
  );
  const controls = useMemo((): ShellControls => {
    const requestView = (view: MainView, arrival: ViewArrival) => {
      dispatch({ type: "show_requested", view, arrival });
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
  }, []);
  const { view, undo: offer } = state;
  const navigation = useMemo(
    (): Navigation => ({ current: view, show: controls.show, toggleAsk: controls.toggleAsk }),
    [view, controls],
  );
  useAppViewRequests(controls.requestView);
  useCommands(useMemo(() => shellCommands(controls), [controls]));
  const undo = useMemo(
    (): UndoDelete => ({
      offer,
      meetingDeleted: (meeting, deletedFrom) => {
        dispatch({ type: "meeting_deleted", meeting, deletedFrom });
      },
      dropOffer: () => {
        dispatch({ type: "undo_dropped" });
      },
    }),
    [offer],
  );
  useCommandKeys(keyAccess(state));
  useDraftReport(state.drafts);
  return { state, dispatch, navigation, controls, holds, undo };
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
  const { state, dispatch, navigation, controls, holds, undo } = useShell(initialView);
  const { view, askPanel, modal } = state;
  return (
    <NavigationContext value={navigation}>
      <ShellHoldsContext value={holds}>
        <UndoDeleteContext value={undo}>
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
              <CrashBoundary key={screenKey(view)} subject="This screen" onCrash={reportCrash}>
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
        </UndoDeleteContext>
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
