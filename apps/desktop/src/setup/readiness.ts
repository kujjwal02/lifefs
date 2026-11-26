// Where one Setup step stands, and the status word its row shows.
import type { SettingsRow } from "../gen/bindings";
import type { RowStatus } from "../settings/row-status";

/** The statuses of an open step: the ones that leave something to do. */
type OpenStatus = Exclude<RowStatus, "on" | "working">;

/** The button of an open step: it opens the Settings row whose own control fixes the step. */
export interface StepFix {
  readonly label: string;
  readonly row: SettingsRow;
}

/** Where a step stands, with one sentence that says why. */
export type StepReadiness =
  | { readonly state: "done"; readonly reason: string }
  | {
      readonly state: "open";
      readonly status: OpenStatus;
      readonly reason: string;
      readonly fix: StepFix;
    }
  /** Nothing to do and nothing wrong: it picks up again by itself. It reads Off, with no button. */
  | { readonly state: "idle"; readonly reason: string }
  /** Installing or checking: the step finishes without the user. */
  | { readonly state: "working"; readonly reason: string }
  /** The facts behind the step could not be read. */
  | { readonly state: "unread"; readonly reason: string };

/** The step's status word. An unread step has none: its reason says what could not be read. */
export function stepRowStatus(readiness: StepReadiness): RowStatus | undefined {
  switch (readiness.state) {
    case "done":
      return "on";
    case "open":
      return readiness.status;
    case "idle":
      return "off";
    case "working":
      return "working";
    case "unread":
      return undefined;
  }
}

/**
 * A step's readiness from the status its row maps to, so the step and its row read one mapping.
 * `fix` is the button an open step shows.
 */
export function stepReadiness(status: RowStatus, reason: string, fix: StepFix): StepReadiness {
  switch (status) {
    case "on":
      return { state: "done", reason };
    case "working":
      return { state: "working", reason };
    case "needs_you":
    case "not_set_up":
    case "off":
      return { state: "open", status, reason, fix };
  }
}
