// The main window shell's one state: the shown view, the Ask panel, and what holds the keys.
// Every change goes through `step`, so a Cmd key, the palette, a screen's dialog and the
// unsaved-draft prompt can never disagree.
import type { AskPanelState } from "./sidebar";
import type { MainView } from "./view";

/**
 * What holds the window's keys. Command keys run only while nothing does; Cmd+K works while the
 * palette holds them, to close it. `dialog` is a screen's own Confirm or Dialog.
 */
export type ShellModal =
  | { readonly holder: "none" }
  | { readonly holder: "palette" }
  | { readonly holder: "dialog" }
  | { readonly holder: "leave_prompt"; readonly target: MainView };

/** Whether the screen on show holds a note draft that leaving it would drop. */
export type DraftState = "none" | "unsaved";

export interface ShellState {
  readonly view: MainView;
  readonly askPanel: AskPanelState;
  readonly modal: ShellModal;
}

/** Where a request to show a view came from. A mount request repeats the window's own URL. */
export type ViewArrival = "owner" | "app_mount" | "app_event";

export type ShellEvent =
  | {
      readonly type: "show_requested";
      readonly view: MainView;
      readonly arrival: ViewArrival;
      readonly draft: DraftState;
    }
  | { readonly type: "leave_confirmed" }
  | { readonly type: "leave_cancelled" }
  | { readonly type: "palette_toggled" }
  | { readonly type: "palette_closed" }
  | { readonly type: "dialog_opened" }
  | { readonly type: "dialog_closed" }
  | { readonly type: "ask_toggled" }
  | { readonly type: "ask_closed" };

export function initialShell(view: MainView): ShellState {
  return { view, askPanel: "closed", modal: { holder: "none" } };
}

/** One key per screen. A new place in the same meeting keeps its page, so the page seeks. */
export function screenKey(view: MainView): string {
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

const isSameView = (left: MainView, right: MainView) =>
  JSON.stringify(left) === JSON.stringify(right);

function showRequested(
  state: ShellState,
  event: Extract<ShellEvent, { type: "show_requested" }>,
): ShellState {
  // The window's URL already opened this view; a second object would seek again.
  if (event.arrival === "app_mount" && isSameView(state.view, event.view)) return state;
  const leavesScreen = screenKey(state.view) !== screenKey(event.view);
  if (leavesScreen && event.draft === "unsaved") {
    return { ...state, modal: { holder: "leave_prompt", target: event.view } };
  }
  return { ...state, view: event.view };
}

/** Cmd+K opens or closes the palette; a dialog or the leave prompt keeps it shut. */
function togglePalette(state: ShellState): ShellState {
  switch (state.modal.holder) {
    case "none":
      return { ...state, modal: { holder: "palette" } };
    case "palette":
      return { ...state, modal: { holder: "none" } };
    case "dialog":
    case "leave_prompt":
      return state;
  }
}

/** The next shell state. An event that does not apply in the current state changes nothing. */
export function step(state: ShellState, event: ShellEvent): ShellState {
  const { modal } = state;
  switch (event.type) {
    case "show_requested":
      return showRequested(state, event);
    case "leave_confirmed":
      return modal.holder === "leave_prompt"
        ? { ...state, view: modal.target, modal: { holder: "none" } }
        : state;
    case "leave_cancelled":
      return modal.holder === "leave_prompt" ? { ...state, modal: { holder: "none" } } : state;
    case "palette_toggled":
      return togglePalette(state);
    case "palette_closed":
      return modal.holder === "palette" ? { ...state, modal: { holder: "none" } } : state;
    case "dialog_opened":
      return modal.holder === "none" ? { ...state, modal: { holder: "dialog" } } : state;
    case "dialog_closed":
      return modal.holder === "dialog" ? { ...state, modal: { holder: "none" } } : state;
    case "ask_toggled":
      return { ...state, askPanel: state.askPanel === "open" ? "closed" : "open" };
    case "ask_closed":
      return { ...state, askPanel: "closed" };
  }
}
