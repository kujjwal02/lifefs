// The Chrome extension step, shared by Setup and the extension's row in Recording.
import type { ChromeBrowser, ExtensionStatus } from "../gen/bindings";
import { extensionStatus } from "../settings/row-status";
import { type StepReadiness, stepReadiness } from "./readiness";
import type { ShownTimes } from "../shown-times";

function browserName(browser: ChromeBrowser): string {
  switch (browser) {
    case "chrome":
      return "Chrome";
    case "edge":
      return "Edge";
    case "brave":
      return "Brave";
    case "chromium":
    case "unnamed":
      return "your browser";
  }
}

export function extensionReadiness(extension: ExtensionStatus, times: ShownTimes): StepReadiness {
  const fix = { row: "chrome-extension", label: "Install" } as const;
  const status = extensionStatus(extension);
  switch (extension.state) {
    case "connected": {
      const version =
        extension.version.kind === "named" ? `, version ${extension.version.version}` : "";
      return stepReadiness(
        status,
        `Connected in ${browserName(extension.browser)}${version}.`,
        fix,
      );
    }
    case "never_seen":
      return stepReadiness(status, "Adds Meet captions, chat and who spoke.", fix);
    case "stale":
      // Chrome closed for a while: the extension reconnects when it opens, so no button helps.
      return {
        state: "idle",
        reason: `Not heard from since ${times.stamp(extension.last_seen_at)}. It reconnects when Chrome opens.`,
      };
    case "version_mismatch":
      return stepReadiness(
        status,
        `The extension does not match lifefs ${extension.app_version}. Load the extension from this build.`,
        { ...fix, label: "Update" },
      );
  }
}
