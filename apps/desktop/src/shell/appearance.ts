// Keeps `data-theme` on this window in step with the Appearance setting. "System" removes the
// attribute, so the tokens' `light-dark()` follows macOS live with no restart.
import { applyShell, type WindowKind } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { type Appearance, commands, events } from "../gen/bindings";

export function useAppearance(window: WindowKind): void {
  useEffect(() => {
    const apply = (theme: Appearance) => {
      applyShell(document.documentElement, { window, theme });
    };
    apply("system");
    // A plain browser preview has no Tauri side and stays on the OS theme.
    if (!isTauri()) return undefined;
    // A change event is newer than the stored value, so the stored value never overwrites it.
    let hasChanged = false;
    void commands.desktopPreferences().then((preferences) => {
      if (!hasChanged) apply(preferences.appearance);
    });
    const stop = events.appearanceChanged.listen(({ payload }) => {
      hasChanged = true;
      apply(payload.appearance);
    });
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, [window]);
}
