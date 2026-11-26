// The one way a screen opens the Settings window, at a pane or at a row. Outside the app there is
// no window to open, so both do nothing. A rejected command shows as a message beside the button.
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands, type SettingsPane, type SettingsRow } from "./gen/bindings";
import { failureMessage } from "./server/api";

type SettingsTarget =
  | { readonly kind: "pane"; readonly pane: SettingsPane }
  | { readonly kind: "row"; readonly row: SettingsRow };

function openTarget(target: SettingsTarget): Promise<void> {
  if (!isTauri()) return Promise.resolve();
  switch (target.kind) {
    case "pane":
      return commands.openSettings(target.pane);
    case "row":
      // The app knows which pane holds each row, so it switches the pane and the row scrolls in.
      return commands.openSettingsRow(target.row);
  }
}

export function useOpenSettings() {
  const open = useMutation({ mutationFn: openTarget });
  return {
    openPane: (pane: SettingsPane) => {
      open.mutate({ kind: "pane", pane });
    },
    openRow: (row: SettingsRow) => {
      open.mutate({ kind: "row", row });
    },
    errorMessage: open.isError ? failureMessage(open.error) : null,
  };
}
