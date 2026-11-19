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
 * click means the person is still in the call, and clears it.
 */
type LeaveIntent = "none" | "pressed";

/** Whether Meet said it removed this person. */
type Removal = "none" | "removed";

/** Where a click in the page landed: Leave, inside a dialog Leave opened, or anywhere else. */
export type ClickTarget = "leave" | "dialog" | "other";

export interface CallExit {
  readonly controls: Controls;
  readonly leave: LeaveIntent;
  readonly removal: Removal;
}

export type ExitFact =
  | { readonly kind: "controls_seen" }
  | { readonly kind: "controls_missing"; readonly nowMs: number }
  | { readonly kind: "click"; readonly target: ClickTarget }
  | { readonly kind: "self_removed" }
  | { readonly kind: "unloading"; readonly nowMs: number };

export type ExitDecision =
  | { readonly kind: "stay" }
  | {
      readonly kind: "end";
      readonly reason: "left" | "kicked" | "page_unload";
      readonly atMs: number;
    }
  /** The page unloads with no end decided: the worker learns it so a close reads as a close. */
  | { readonly kind: "unloading" };

export const inCall: CallExit = { controls: { kind: "shown" }, leave: "none", removal: "none" };

const stay: ExitDecision = { kind: "stay" };

/** The end a vanish at `atMs` shows, or none yet. */
function endOfVanish(exit: CallExit, atMs: number, nowMs: number): ExitDecision {
  if (exit.removal === "removed") return { kind: "end", reason: "kicked", atMs };
  switch (exit.leave) {
    case "pressed":
      return { kind: "end", reason: "left", atMs };
    case "none":
      // A drop. After the window the worker gives a reloaded page, it is not coming back.
      return nowMs - atMs >= RESUME_WINDOW_MS ? { kind: "end", reason: "page_unload", atMs } : stay;
  }
}

function leaveAfterClick(leave: LeaveIntent, target: ClickTarget): LeaveIntent {
  switch (target) {
    case "leave":
      return "pressed";
    case "dialog":
      return leave;
    case "other":
      return "none";
  }
}

export function stepExit(
  exit: CallExit,
  fact: ExitFact,
): { readonly exit: CallExit; readonly decision: ExitDecision } {
  switch (fact.kind) {
    case "controls_seen":
      return { exit: { ...exit, controls: { kind: "shown" } }, decision: stay };
    case "controls_missing": {
      const atMs = exit.controls.kind === "vanished" ? exit.controls.atMs : fact.nowMs;
      const next: CallExit = { ...exit, controls: { kind: "vanished", atMs } };
      return { exit: next, decision: endOfVanish(next, atMs, fact.nowMs) };
    }
    case "click":
      return { exit: { ...exit, leave: leaveAfterClick(exit.leave, fact.target) }, decision: stay };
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
      // A Leave press whose vanish no tick saw yet is still a leave.
      return {
        exit,
        decision:
          exit.leave === "pressed"
            ? { kind: "end", reason: "left", atMs: fact.nowMs }
            : { kind: "unloading" },
      };
  }
}
