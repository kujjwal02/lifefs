// Where one Setup step stands, and the status word its row shows.
import type { SettingsRow } from "../gen/bindings";
import type { RowStatus } from "../settings/row-status";

/** The button of an open step: it opens the Settings row whose own control fixes the step. */
interface StepFix {
  readonly label: string;
  readonly row: SettingsRow;
}

/** Where a step stands, with one sentence that says why. */
export type StepReadiness =
  | { readonly state: "done"; readonly reason: string }
  | {
      readonly state: "open";
      readonly status: "needs_you" | "not_set_up" | "off";
      readonly reason: string;
      readonly fix: StepFix;
    }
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
    case "working":
      return "working";
    case "unread":
      return undefined;
  }
}
