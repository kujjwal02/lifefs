// The Chrome extension step, shared by Setup and the extension's row in Recording.
import { istClock } from "../format";
import type { ChromeBrowser, ExtensionStatus } from "../gen/bindings";
import type { StepReadiness } from "./readiness";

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

export function extensionReadiness(extension: ExtensionStatus): StepReadiness {
  const fix = { row: "chrome-extension", label: "Install" } as const;
  switch (extension.state) {
    case "connected": {
      const version =
        extension.version.kind === "named" ? `, version ${extension.version.version}` : "";
      return { state: "done", reason: `Connected in ${browserName(extension.browser)}${version}.` };
    }
    case "never_seen":
      return {
        state: "open",
        status: "not_set_up",
        reason: "Adds Meet captions, chat and who spoke.",
        fix,
      };
    // Chrome closed for a while is not a fault, so the step reads Off, not Needs you.
    case "stale":
      return {
        state: "open",
        status: "off",
        reason: `Not heard from since ${istClock(extension.last_seen_at)} IST. It reconnects when Chrome opens.`,
        fix: { ...fix, label: "Check" },
      };
    case "version_mismatch":
      return {
        state: "open",
        status: "needs_you",
        reason: `The extension does not match lifefs ${extension.app_version}. Load the extension from this build.`,
        fix: { ...fix, label: "Update" },
      };
  }
}
