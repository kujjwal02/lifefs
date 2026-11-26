// The one way a screen opens the main window on a view. Outside the app there is no window to
// open, so it does nothing. A rejected command shows as a message beside the button.
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands, type MainTarget } from "./gen/bindings";
import { wholeCall } from "./main-window/meeting/played-file";
import { failureMessage } from "./server/api";

export function useOpenMain() {
  const open = useMutation({
    mutationFn: (target: MainTarget) =>
      isTauri() ? commands.openMainView(target) : Promise.resolve(),
  });
  return {
    openCall: (folderName: string) => {
      open.mutate({ view: "call", folder_name: folderName, media: wholeCall, at_ms: 0 });
    },
    errorMessage: open.isError ? failureMessage(open.error) : null,
  };
}
