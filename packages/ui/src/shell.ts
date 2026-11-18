/** Which window the page renders in. Floating windows have a transparent background. */
export type WindowKind = "main" | "tray" | "floating" | "popup";

/** "system" follows the OS appearance. */
export type ThemePreference = "system" | "light" | "dark";

export interface ShellState {
  readonly window: WindowKind;
  readonly theme: ThemePreference;
}

/**
 * Writes the window kind and theme onto `<html>` once at start-up and on theme change.
 * tokens.css reads `data-window` and `data-theme`; nothing else should set them.
 */
export function applyShell(root: HTMLElement, shell: ShellState): void {
  root.dataset["window"] = shell.window;
  if (shell.theme === "system") {
    delete root.dataset["theme"];
  } else {
    root.dataset["theme"] = shell.theme;
  }
}
