// Which Meet tab the worker should record: one whose session captures now.
import { MEET_ORIGIN } from "../shared/names";
import type { SessionBook } from "../worker/session-book";
import type { CaptureTarget, Wanted } from "./capture-rules";

// Meet serves calls at /<code> and at /meet/<code>, as content/tab-session.ts reads it. The code
// is the call key the desktop names the call folder by.
const MEETING_CODE_PATTERN = /^(?:\/meet)?\/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:\/|$)/;

function meetingCodeOf(url: string): string | undefined {
  return MEETING_CODE_PATTERN.exec(new URL(url).pathname)?.[1];
}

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
    const meetingCode = meetingCodeOf(url);
    if (meetingCode === undefined) continue;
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
