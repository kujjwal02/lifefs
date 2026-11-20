// The toolbar icon of each Meet tab: whether lifefs captures the tab's call, and whether the
// desktop app is reachable.
import type { LinkStatus } from "../shared/native-messages";
import { MEET_TABS } from "../shared/names";
import { type SessionBook, sessionOfTab } from "./session-book";

type Icon = "recording" | "idle" | "off";

interface Look {
  readonly icon: Icon;
  readonly badge: string;
  readonly title: string;
}

const BADGE_COLOURS: Readonly<Record<Icon, string | undefined>> = {
  recording: "#d93025",
  off: "#5f6368",
  idle: undefined,
};

// The live set has a red dot; "off" keeps the plain icon and says so in its badge.
function iconPaths(icon: Icon): Record<number, string> {
  const set = icon === "recording" ? "extension-live" : "extension";
  return { 16: `icons/${set}-16.png`, 32: `icons/${set}-32.png` };
}

/** Pure: the look of one tab. `clickTabId` is the tab whose video waits for a click. */
function lookOf(
  book: SessionBook,
  tabId: number,
  link: LinkStatus | undefined,
  clickTabId: number | undefined,
): Look {
  if (link?.kind === "not_reachable") {
    return { icon: "off", badge: "OFF", title: "lifefs desktop app is not reachable" };
  }
  if (link?.kind === "protocol_mismatch") {
    return {
      icon: "off",
      badge: "OFF",
      title: "lifefs desktop app and extension are on different versions",
    };
  }
  const held = sessionOfTab(book, tabId);
  if (!held) return { icon: "idle", badge: "", title: "lifefs: no call in this tab" };
  const session = held[1];
  switch (session.phase) {
    case "attached":
    case "away":
      switch (session.recording.kind) {
        case "stopped":
          return { icon: "idle", badge: "", title: "lifefs: capture stopped" };
        case "declined":
          return { icon: "idle", badge: "", title: "lifefs: not recorded, Meet was paused" };
        case "unjudged":
          return { icon: "idle", badge: "", title: "lifefs: not recorded, its start was missed" };
        case "capturing":
          break;
      }
      // Chrome gives the tab's video only after the user invokes the extension on the tab.
      return tabId === clickTabId
        ? {
            icon: "recording",
            badge: "VID",
            title: "lifefs: capturing this call; click to record its video too",
          }
        : { icon: "recording", badge: "", title: "lifefs: capturing this call" };
    case "ended":
      return { icon: "idle", badge: "", title: "lifefs: call ended" };
  }
}

export async function showLooks(
  book: SessionBook,
  link: LinkStatus | undefined,
  clickTabId: number | undefined,
): Promise<void> {
  const tabs = await chrome.tabs.query({ url: MEET_TABS });
  for (const tab of tabs) {
    const tabId = tab.id;
    if (tabId === undefined) continue;
    const look = lookOf(book, tabId, link, clickTabId);
    const path = iconPaths(look.icon);
    await chrome.action.setIcon({ tabId, path }).catch(() => undefined);
    await chrome.action.setBadgeText({ tabId, text: look.badge }).catch(() => undefined);
    const color = BADGE_COLOURS[look.icon];
    if (color !== undefined) {
      await chrome.action.setBadgeBackgroundColor({ tabId, color }).catch(() => undefined);
    }
    await chrome.action.setTitle({ tabId, title: look.title }).catch(() => undefined);
  }
}
