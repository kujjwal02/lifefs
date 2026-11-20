// How a screen tells the shell what it holds: an open dialog, which takes the Cmd keys, or an
// unsaved note draft, which a page change must ask about before it drops it.
import { createContext, type ReactNode, useContext, useEffect } from "react";
import type { DraftState } from "./shell-state";

export interface ShellHolds {
  /** Marks a screen dialog open until the returned function runs. */
  readonly openDialog: () => () => void;
  /** Marks an unsaved draft until the returned function runs. */
  readonly holdDraft: () => () => void;
}

export const ShellHoldsContext = createContext<ShellHolds | null>(null);

function useShellHolds(): ShellHolds {
  const holds = useContext(ShellHoldsContext);
  if (holds === null) throw new Error("ShellHoldsContext: render inside the main window");
  return holds;
}

/** Wrap a screen's mounted dialog in it, so Cmd keys wait while the dialog is open. */
export function DialogHold({ children }: { readonly children: ReactNode }): ReactNode {
  const { openDialog } = useShellHolds();
  useEffect(openDialog, [openDialog]);
  return children;
}

/** Tells the shell while a draft would be lost by leaving the screen. */
export function useDraftHold(draft: DraftState): void {
  const { holdDraft } = useShellHolds();
  useEffect(() => {
    switch (draft) {
      case "none":
        return undefined;
      case "unsaved":
        return holdDraft();
    }
  }, [draft, holdDraft]);
}
