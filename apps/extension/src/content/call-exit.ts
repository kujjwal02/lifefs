// How a tab's call ends (decision 55). One pure step over the page's facts. No time window
// guesses their order: `left` and `kicked` rest on a fact the person or Meet gave, and a vanish
// with neither is a drop the same session may come back from.
import { RESUME_WINDOW_MS } from "../shared/names";

/**
 * Whether the call controls show. They vanish for a reconnect overlay or a slow render too, so a
 * vanish with no Leave press keeps the session, which goes on if they come back.
 */
type Controls = { readonly kind: "shown" } | { readonly kind: "vanished"; readonly atMs: number };

/**
 * Whether the person asked to leave, as an order of clicks: a click on Leave sets it, and clicks
 * inside the "End call for everyone" dialog keep it (its buttons carry no leave icon). Any other
 * click means the person is still in the call, and clears it. `confirming` is a press whose
 * dialog showed. After "Just leave" the dialog closes a moment before the controls go, so one
 * check with the dialog gone gives `dialog_closed`, still a leave. A second check with the controls
 * still shown means a Cancel or Escape, and clears it.
 */
type LeaveIntent = "none" | "pressed" | "confirming" | "dialog_closed";

/** Whether Meet said it removed this person. */
type Removal = "none" | "removed";

/** Where a click in the page landed: Leave, inside a dialog Leave opened, or anywhere else. */
export type ClickTarget = "leave" | "dialog" | "other";

/** A click, with the dialogs shown at a Leave press, which only that press needs. */
export type Click =
  | { readonly target: "leave"; readonly dialogsShown: ReadonlySet<Element> }
  | { readonly target: "dialog" | "other" };

export interface CallExit {
  readonly controls: Controls;
  readonly leave: LeaveIntent;
  /**
   * The dialogs shown at the last Leave press. Only a dialog that opened after it is the "End
   * call for everyone" choice; one open before, such as settings, keeps no press.
   */
  readonly dialogsAtLeave: ReadonlySet<Element>;
  readonly removal: Removal;
}

export type ExitFact =
  | { readonly kind: "controls_seen"; readonly isDialogShown: boolean }
  | { readonly kind: "controls_missing"; readonly nowMs: number }
  | { readonly kind: "click"; readonly click: Click }
  | { readonly kind: "self_removed" }
  | { readonly kind: "unloading"; readonly nowMs: number };

export type ExitDecision =
  | { readonly kind: "stay" }
  | {
      readonly kind: "end";
      readonly reason: "left" | "kicked" | "page_unload";
      readonly atMs: number;
    }
  /**
   * The page unloads with no end decided: the worker learns it so a close reads as a close.
   * `callSeenAtMs` is when the page last showed the call.
   */
  | { readonly kind: "unloading"; readonly callSeenAtMs: number };

const NO_DIALOGS: ReadonlySet<Element> = new Set();

export const inCall: CallExit = {
  controls: { kind: "shown" },
  leave: "none",
  dialogsAtLeave: NO_DIALOGS,
  removal: "none",
};

const stay: ExitDecision = { kind: "stay" };

/** The end a vanish at `atMs` shows, or none yet. */
function endOfVanish(exit: CallExit, atMs: number, nowMs: number): ExitDecision {
  if (exit.removal === "removed") return { kind: "end", reason: "kicked", atMs };
  switch (exit.leave) {
    case "pressed":
    case "confirming":
    case "dialog_closed":
      return { kind: "end", reason: "left", atMs };
    case "none":
      // A drop. After the window the worker gives a reloaded page, it is not coming back.
      return nowMs - atMs >= RESUME_WINDOW_MS ? { kind: "end", reason: "page_unload", atMs } : stay;
  }
}

function exitAfterClick(exit: CallExit, click: Click): CallExit {
  switch (click.target) {
    case "leave":
      return { ...exit, leave: "pressed", dialogsAtLeave: click.dialogsShown };
    case "dialog":
      return exit;
    case "other":
      return { ...exit, leave: "none", dialogsAtLeave: NO_DIALOGS };
  }
}

// The controls still show, so a dialog that closed after a Leave press was not a leave.
function leaveWhileShown(leave: LeaveIntent, isDialogShown: boolean): LeaveIntent {
  switch (leave) {
    case "none":
      return "none";
    case "pressed":
      return isDialogShown ? "confirming" : "pressed";
    case "confirming":
      return isDialogShown ? "confirming" : "dialog_closed";
    case "dialog_closed":
      return isDialogShown ? "confirming" : "none";
  }
}

export function stepExit(
  exit: CallExit,
  fact: ExitFact,
): { readonly exit: CallExit; readonly decision: ExitDecision } {
  switch (fact.kind) {
    case "controls_seen": {
      const leave = leaveWhileShown(exit.leave, fact.isDialogShown);
      return { exit: { ...exit, controls: { kind: "shown" }, leave }, decision: stay };
    }
    case "controls_missing": {
      const atMs = exit.controls.kind === "vanished" ? exit.controls.atMs : fact.nowMs;
      const next: CallExit = { ...exit, controls: { kind: "vanished", atMs } };
      return { exit: next, decision: endOfVanish(next, atMs, fact.nowMs) };
    }
    case "click":
      return { exit: exitAfterClick(exit, fact.click), decision: stay };
    case "self_removed": {
      const next: CallExit = { ...exit, removal: "removed" };
      // The controls went first and the notice came after: end now, at the vanish.
      const decision: ExitDecision =
        exit.controls.kind === "vanished"
          ? { kind: "end", reason: "kicked", atMs: exit.controls.atMs }
          : stay;
      return { exit: next, decision };
    }
    case "unloading":
      return { exit, decision: decideUnloading(exit, fact.nowMs) };
  }
}

// A Leave press whose vanish no tick saw yet is still a leave.
function decideUnloading(exit: CallExit, nowMs: number): ExitDecision {
  switch (exit.leave) {
    case "pressed":
    case "confirming":
    case "dialog_closed":
      return { kind: "end", reason: "left", atMs: nowMs };
    case "none":
      return {
        kind: "unloading",
        callSeenAtMs: exit.controls.kind === "vanished" ? exit.controls.atMs : nowMs,
      };
  }
}
