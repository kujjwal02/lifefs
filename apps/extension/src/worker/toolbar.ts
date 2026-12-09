// The toolbar icon of each Meet tab: whether lifefs captures the tab's call, whether its captions
// flow, and whether the desktop app is reachable.
import type { CallStatus, LinkStatus } from "../shared/native-messages";
import { MEET_TABS } from "../shared/names";
import type { CaptionLook, CaptionProblem } from "../shared/tab-messages";
import { callOfSession } from "./call-status";
import { type CaptionLooks, captionLookOf } from "./caption-looks";
import { type SessionBook, sessionOfTab } from "./session-book";

type Icon = "recording" | "idle" | "off";
/** The badge's background. "problem" is a call that captures with no captions. */
type BadgeTone = "recording" | "problem" | "off" | "none";

interface Look {
  readonly icon: Icon;
  readonly badge: string;
  readonly tone: BadgeTone;
  readonly title: string;
}

/** What the worker knows of the tabs beside the session book. */
export interface TabFacts {
  /** The tab whose video waits for a click. */
  readonly clickTabId: number | undefined;
  /** The tab whose video records now. */
  readonly recordingTabId: number | undefined;
  /** Each tab's caption look, as the tab last posted it. */
  readonly captionLooks: CaptionLooks;
  /** The calls the app last reported, or none once the app is silent. The app sees what a tab
   * cannot: a lost extension link, a closed Meet page, so its caption problem outranks the tab's
   * look. */
  readonly appCalls: readonly CallStatus[];
}

const BADGE_COLOURS: Readonly<Record<BadgeTone, string | undefined>> = {
  recording: "#d93025",
  problem: "#b06000",
  off: "#5f6368",
  none: undefined,
};

// The live set has a red dot; "off" keeps the plain icon and says so in its badge.
function iconPaths(icon: Icon): Record<number, string> {
  const set = icon === "recording" ? "extension-live" : "extension";
  return { 16: `icons/${set}-16.png`, 32: `icons/${set}-32.png` };
}

const idle = (title: string): Look => ({ icon: "idle", badge: "", tone: "none", title });
const off = (title: string): Look => ({ icon: "off", badge: "OFF", tone: "off", title });

function problemTitle(problem: CaptionProblem): string {
  switch (problem) {
    case "no_captions":
      return "no captions in this call; turn captions on in Meet";
    case "captions_refused":
      return "Meet refuses captions in this call";
    case "frames_failing":
      return "this call's captions cannot be read";
  }
}

// Badge states from meeting-capture `extension/background.js:306-348` at 9ea7e3a: "!" for a
// call with a problem, "REC!" when the tab's video still records, "…" while captions are awaited.
function capturingLook(tabId: number, sessionId: string, facts: TabFacts): Look {
  // Chrome gives the tab's video only after the user invokes the extension on the tab.
  if (tabId === facts.clickTabId) {
    return {
      icon: "recording",
      badge: "VID",
      tone: "recording",
      title: "lifefs: capturing this call; click to record its video too",
    };
  }
  const appCall = callOfSession(facts.appCalls, sessionId);
  if (appCall?.state === "problem") {
    // The app's state covers captions only: the call's audio keeps recording, so the icon stays
    // live and the badge marks the captions.
    const cause = appCall.reason_text ?? "captions problem";
    return tabId === facts.recordingTabId
      ? {
          icon: "recording",
          badge: "REC!",
          tone: "problem",
          title: `lifefs: recording video; ${cause}`,
        }
      : {
          icon: "recording",
          badge: "!",
          tone: "problem",
          title: `lifefs: capturing this call; ${cause}`,
        };
  }
  // A tab that has not posted yet has read no caption.
  const look: CaptionLook = captionLookOf(facts.captionLooks, tabId, sessionId) ?? {
    kind: "waiting",
  };
  switch (look.kind) {
    case "flowing":
      return { icon: "recording", badge: "", tone: "none", title: "lifefs: capturing this call" };
    case "waiting":
      return { icon: "idle", badge: "…", tone: "off", title: "lifefs: waiting for captions" };
    case "problem":
      // A bare "!" would hide that the tab's video still records.
      return tabId === facts.recordingTabId
        ? {
            icon: "recording",
            badge: "REC!",
            tone: "problem",
            title: `lifefs: recording video; ${problemTitle(look.problem)}`,
          }
        : {
            icon: "idle",
            badge: "!",
            tone: "problem",
            title: `lifefs: ${problemTitle(look.problem)}`,
          };
  }
}

/** Pure: the look of one tab. */
function lookOf(
  book: SessionBook,
  tabId: number,
  link: LinkStatus | undefined,
  facts: TabFacts,
): Look {
  if (link?.kind === "not_reachable") return off("lifefs desktop app is not reachable");
  if (link?.kind === "protocol_mismatch") {
    return off("lifefs desktop app and extension are on different versions");
  }
  const held = sessionOfTab(book, tabId);
  if (!held) return idle("lifefs: no call in this tab");
  const session = held[1];
  switch (session.phase) {
    case "attached":
    case "away":
      switch (session.recording.kind) {
        case "stopped":
          return idle("lifefs: capture stopped");
        case "declined":
          return idle("lifefs: not recorded, Meet was paused");
        case "unjudged":
          return idle("lifefs: not recorded, its start was missed");
        case "capturing":
        case "resuming":
          return capturingLook(tabId, held[0], facts);
      }
    // eslint-disable-next-line no-fallthrough -- the inner switch returns on every recording kind.
    case "ended":
      return idle("lifefs: call ended");
  }
}

export async function showLooks(
  book: SessionBook,
  link: LinkStatus | undefined,
  facts: TabFacts,
): Promise<void> {
  const tabs = await chrome.tabs.query({ url: MEET_TABS });
  for (const tab of tabs) {
    const tabId = tab.id;
    if (tabId === undefined) continue;
    const look = lookOf(book, tabId, link, facts);
    const path = iconPaths(look.icon);
    await chrome.action.setIcon({ tabId, path }).catch(() => undefined);
    await chrome.action.setBadgeText({ tabId, text: look.badge }).catch(() => undefined);
    const color = BADGE_COLOURS[look.tone];
    if (color !== undefined) {
      await chrome.action.setBadgeBackgroundColor({ tabId, color }).catch(() => undefined);
    }
    await chrome.action.setTitle({ tabId, title: look.title }).catch(() => undefined);
  }
}
