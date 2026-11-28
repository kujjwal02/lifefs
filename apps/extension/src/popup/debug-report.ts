// The debug report the popup copies to the clipboard. It names ids, versions, counts, states
// and fault kinds only. Caption text, chat text, titles, names and the Meet code (a join handle)
// never go in it.
import type { PopupView } from "./popup-state";
import { stampLabel } from "./time-labels";

// The reader sees the app's zone; the UTC copy matches the app's stored times.
function timeLabel(atMs: number, timeZone: string): string {
  return `${stampLabel(atMs, timeZone)} (${new Date(atMs).toISOString()})`;
}

function tabLines(view: PopupView): string[] {
  const tab = view.tab;
  switch (tab.kind) {
    case "loading":
      return ["tab: loading"];
    case "not_meet":
      return ["tab: not a Meet tab"];
    case "no_answer":
      return [`tab: ${String(tab.tabId)}, content script did not answer`];
    case "meet": {
      const status = tab.status;
      if (status.kind === "no_call") return [`tab: ${String(tab.tabId)}, no call`];
      return [
        `tab: ${String(tab.tabId)}`,
        `session_id: ${status.session_id}`,
        `started: ${timeLabel(status.started_ms, view.timeZone)}`,
        `capture: ${status.capture}`,
        `captions: ${JSON.stringify(status.captions)}`,
        `lines: captions ${String(status.caption_lines)}, chat ${String(status.chat_lines)}, people ${String(status.people)}`,
        `caption_source: ${JSON.stringify(status.caption_source)}`,
      ];
    }
  }
}

export function debugReport(view: PopupView): string {
  const manifest = chrome.runtime.getManifest();
  const chromeVersion = /Chrome\/([\d.]+)/.exec(navigator.userAgent)?.[1] ?? "unknown";
  const errors = view.errors.map((fault) => {
    const ids = [fault.session_id, fault.seq === undefined ? undefined : String(fault.seq)]
      .filter((id) => id !== undefined)
      .join(":");
    return `  ${timeLabel(fault.at_ms, view.timeZone)} ${fault.kind}${ids ? ` ${ids}` : ""}`;
  });
  return [
    "lifefs Meet extension debug report",
    `at: ${timeLabel(view.readAtMs, view.timeZone)}`,
    `extension: ${manifest.version} (${chrome.runtime.id})`,
    `chrome: ${chromeVersion}`,
    `desktop app: ${JSON.stringify(view.link ?? { kind: "unknown" })}`,
    `appearance: ${view.appearance}`,
    `time zone: ${view.timeZone}`,
    `unacked lines for this call: ${String(view.unackedLines)}`,
    ...tabLines(view),
    `errors (${String(view.errors.length)}):`,
    ...errors,
  ].join("\n");
}
