// Which Meet tab the worker should record: one whose session captures now.
import { meetingCodeOfPath } from "../shared/meeting-code";
import { MEET_ORIGIN } from "../shared/names";
import type { CaptureTarget, Wanted } from "./capture-rules";

/** A session that captures now, in its tab. The worker's session book lists them. */
export interface CapturingSession {
  readonly sessionId: string;
  readonly tabId: number;
}

interface Candidate {
  readonly target: CaptureTarget;
  readonly activeRank: number;
}

/** Among tabs whose session captures, the active one, else the highest tab id. */
export async function wantedTab(sessions: readonly CapturingSession[]): Promise<Wanted> {
  const candidates: Candidate[] = [];
  for (const { sessionId, tabId } of sessions) {
    const tab = await chrome.tabs.get(tabId).catch(() => undefined);
    const url = tab?.url;
    if (tab === undefined || url?.startsWith(MEET_ORIGIN) !== true) continue;
    // The host checks the code is a call key, as the desktop does for the call's audio.
    const meetingCode = meetingCodeOfPath(new URL(url).pathname);
    candidates.push({
      target: { tabId, sessionId, meetingCode },
      activeRank: tab.active ? 1 : 0,
    });
  }
  candidates.sort((a, b) => b.activeRank - a.activeRank || b.target.tabId - a.target.tabId);
  const first = candidates[0];
  return first === undefined ? { kind: "none" } : { kind: "tab", target: first.target };
}

/** Names the sessions that capture now and their tabs, to tell when the wanted tab may change. */
export function capturingSignature(sessions: readonly CapturingSession[]): string {
  return sessions
    .map(({ sessionId, tabId }) => `${sessionId}:${String(tabId)}`)
    .sort()
    .join(",");
}
