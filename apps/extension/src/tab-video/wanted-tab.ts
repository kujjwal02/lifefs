// Which Meet tab the worker should record: one whose session captures now.
import { meetingCodeOfPath } from "../shared/meeting-code";
import { MEET_ORIGIN } from "../shared/names";
import type { SessionBook } from "../worker/session-book";
import type { CaptureTarget, Wanted } from "./capture-rules";

interface Candidate {
  readonly target: CaptureTarget;
  readonly activeRank: number;
}

/** Among tabs whose session captures, the active one, else the highest tab id. */
export async function wantedTab(book: SessionBook): Promise<Wanted> {
  const candidates: Candidate[] = [];
  for (const [sessionId, session] of Object.entries(book.sessions)) {
    if (session.phase !== "attached" || session.recording.kind !== "capturing") continue;
    const tab = await chrome.tabs.get(session.tabId).catch(() => undefined);
    const url = tab?.url;
    if (tab === undefined || url?.startsWith(MEET_ORIGIN) !== true) continue;
    // The host checks the code is a call key, as the desktop does for the call's audio.
    const meetingCode = meetingCodeOfPath(new URL(url).pathname);
    candidates.push({
      target: { tabId: session.tabId, sessionId, meetingCode },
      activeRank: tab.active ? 1 : 0,
    });
  }
  candidates.sort((a, b) => b.activeRank - a.activeRank || b.target.tabId - a.target.tabId);
  const first = candidates[0];
  return first === undefined ? { kind: "none" } : { kind: "tab", target: first.target };
}

/** Names the sessions that capture now and their tabs, to tell when the wanted tab may change. */
export function capturingSignature(book: SessionBook): string {
  return Object.entries(book.sessions)
    .flatMap(([sessionId, session]) =>
      session.phase === "attached" && session.recording.kind === "capturing"
        ? [`${sessionId}:${String(session.tabId)}`]
        : [],
    )
    .sort()
    .join(",");
}
