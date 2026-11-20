// The main window shell's one state: the shown view, the Ask panel, what holds the keys, the
// unsaved drafts and the undo offer. Every change goes through `step`, so a Cmd key, the palette,
// a screen's dialog, the unsaved-draft prompt and the undo offer can never disagree.
import type { DeletedMeeting } from "./client/schema";
import type { AskPanelState } from "./sidebar";
import type { MainView } from "./view";

/** The shell's own overlay. A screen's dialogs are counted apart, in `ShellState.dialogs`. */
export type ShellModal =
  | { readonly holder: "none" }
  | { readonly holder: "palette" }
  | { readonly holder: "leave_prompt"; readonly target: MainView };

/** Whether the screen on show holds a note draft that leaving it would drop. */
export type DraftState = "none" | "unsaved";

/** The last deleted meeting, offered for undo while Meetings stays on show. */
export type UndoOffer =
  | { readonly step: "none" }
  | { readonly step: "offered"; readonly meeting: DeletedMeeting };

export interface ShellState {
  readonly view: MainView;
  readonly askPanel: AskPanelState;
  readonly modal: ShellModal;
  /** Screen dialogs open now. Two can be open at once, so this is a count, not a flag. */
  readonly dialogs: number;
  /** Screen parts holding an unsaved draft now. */
  readonly drafts: number;
  readonly undo: UndoOffer;
}

/** Which Cmd keys reach the commands. */
export type KeyAccess = "all" | "palette_key" | "none";

/** Where a request to show a view came from. A mount request repeats the window's own URL. */
export type ViewArrival = "owner" | "app_mount" | "app_event";

export type ShellEvent =
  | { readonly type: "show_requested"; readonly view: MainView; readonly arrival: ViewArrival }
  | { readonly type: "leave_confirmed" }
  | { readonly type: "leave_cancelled" }
  | { readonly type: "palette_toggled" }
  | { readonly type: "palette_closed" }
  | { readonly type: "dialog_opened" }
  | { readonly type: "dialog_closed" }
  | { readonly type: "draft_held" }
  | { readonly type: "draft_released" }
  | { readonly type: "ask_toggled" }
  | { readonly type: "ask_closed" }
  | {
      readonly type: "meeting_deleted";
      readonly meeting: DeletedMeeting;
      /** The view the delete was asked from. */
      readonly deletedFrom: MainView;
    }
  | { readonly type: "undo_dropped" };

export function initialShell(view: MainView): ShellState {
  return {
    view,
    askPanel: "closed",
    modal: { holder: "none" },
    dialogs: 0,
    drafts: 0,
    undo: { step: "none" },
  };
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

/** The leave prompt and every screen dialog take all keys; the palette keeps only Cmd+K. */
export function keyAccess(state: ShellState): KeyAccess {
  if (state.dialogs > 0) return "none";
  switch (state.modal.holder) {
    case "none":
      return "all";
    case "palette":
      return "palette_key";
    case "leave_prompt":
      return "none";
  }
}

const isSameView = (left: MainView, right: MainView) =>
  JSON.stringify(left) === JSON.stringify(right);

/** Shows `view`. The undo offer belongs to Meetings, so any other view drops it. */
function shown(state: ShellState, view: MainView): ShellState {
  const undo = view.view === "meetings" ? state.undo : { step: "none" as const };
  return { ...state, view, undo, modal: { holder: "none" } };
}

function showRequested(
  state: ShellState,
  event: Extract<ShellEvent, { type: "show_requested" }>,
): ShellState {
  // The window's URL already opened this view; a second object would seek again.
  if (event.arrival === "app_mount" && isSameView(state.view, event.view)) return state;
  const leavesScreen = screenKey(state.view) !== screenKey(event.view);
  if (leavesScreen && state.drafts > 0) {
    return { ...state, modal: { holder: "leave_prompt", target: event.view } };
  }
  // A same-screen request (a seek) keeps the palette open if it was.
  return leavesScreen ? shown(state, event.view) : { ...state, view: event.view };
}

/** Cmd+K opens or closes the palette; a dialog or the leave prompt keeps it shut. */
function togglePalette(state: ShellState): ShellState {
  if (state.dialogs > 0) return state;
  switch (state.modal.holder) {
    case "none":
      return { ...state, modal: { holder: "palette" } };
    case "palette":
      return { ...state, modal: { holder: "none" } };
    case "leave_prompt":
      return state;
  }
}

/**
 * A screen releases only what it held, so a count below 0 is a pairing bug in a screen. It throws,
 * and the window's crash boundary shows it, rather than letting the count drift.
 */
function released(count: number, event: ShellEvent): number {
  if (count === 0) throw new Error(`shell: ${event.type} with nothing held`);
  return count - 1;
}

/**
 * A delete asked from the screen on show, or from Meetings, shows Meetings with the offer. The
 * deleted meeting's draft cannot be saved, so there is nothing to ask about. A delete that ends
 * after the owner moved on leaves them where they are, with no offer.
 */
function meetingDeleted(
  state: ShellState,
  event: Extract<ShellEvent, { type: "meeting_deleted" }>,
): ShellState {
  if (screenKey(state.view) !== screenKey(event.deletedFrom) && state.view.view !== "meetings") {
    return state;
  }
  return {
    ...shown(state, { view: "meetings" }),
    undo: { step: "offered", meeting: event.meeting },
  };
}

/**
 * The next shell state. A close for an overlay that is not open changes nothing: a page change
 * or Cmd+K can close the palette or the prompt before its own dismiss arrives.
 */
export function step(state: ShellState, event: ShellEvent): ShellState {
  const { modal } = state;
  switch (event.type) {
    case "show_requested":
      return showRequested(state, event);
    case "leave_confirmed":
      return modal.holder === "leave_prompt" ? shown(state, modal.target) : state;
    case "leave_cancelled":
      return modal.holder === "leave_prompt" ? { ...state, modal: { holder: "none" } } : state;
    case "palette_toggled":
      return togglePalette(state);
    case "palette_closed":
      return modal.holder === "palette" ? { ...state, modal: { holder: "none" } } : state;
    case "dialog_opened":
      return { ...state, dialogs: state.dialogs + 1 };
    case "dialog_closed":
      return { ...state, dialogs: released(state.dialogs, event) };
    case "draft_held":
      return { ...state, drafts: state.drafts + 1 };
    case "draft_released":
      return { ...state, drafts: released(state.drafts, event) };
    case "ask_toggled":
      return { ...state, askPanel: state.askPanel === "open" ? "closed" : "open" };
    case "ask_closed":
      return { ...state, askPanel: "closed" };
    case "meeting_deleted":
      return meetingDeleted(state, event);
    case "undo_dropped":
      return { ...state, undo: { step: "none" } };
  }
}
