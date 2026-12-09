// The tab's call session. The content script creates the session id (a UUID) when the call
// starts and keeps it in sessionStorage with the meeting code, so a reload of the same meeting in
// this tab within the resume window continues the session. Events are numbered n = 1, 2, ... per
// session; the worker uses n as the event's seq, so the numbers survive a worker restart and an
// extension reload. Events the worker has not stored yet wait in the port's outbox, which the
// tab's sessionStorage keeps across a reload.
import { z } from "zod";
import { type CallEvent, callEnded, callStarted, type CallEndReason } from "../shared/call-events";
import { meetingCodeOfPath } from "../shared/meeting-code";
import { RESUME_WINDOW_MS, TAB_SESSION_KEY } from "../shared/names";
import type { WorkerPort } from "./worker-port";

// Chat ids a session keeps, oldest dropped first. A call has far fewer messages.
const MAX_CHAT_IDS = 1000;

const storedSessionSchema = z.object({
  session_id: z.string(),
  meeting_code: z.string(),
  title: z.string(),
  started_ms: z.number(),
  next_n: z.number().int().positive(),
  last_seen_ms: z.number(),
  caption_lines: z.number(),
  chat_lines: z.number(),
  // A session stored before chat ids were kept has seen none.
  chat_ids: z.array(z.string()).default([]),
});
export type StoredSession = z.infer<typeof storedSessionSchema>;

// Meet titles a call with no calendar event with its own code, which names nothing, so the app
// shows the code instead. A title holding another code is a name someone gave, so it stays. The
// server applies the same rule (`clean_title` in the Meet source crate).
function meetingTitle(code: string): string {
  const fromAttribute = document
    .querySelector("[data-meeting-title]")
    ?.getAttribute("data-meeting-title")
    ?.trim();
  const fromDocument = document.title.replace(/^(Google )?Meet\s*[-–:]\s*/, "").trim();
  // A blank attribute names nothing, so the document title stands in for it as for a missing one.
  const title = fromAttribute === undefined || fromAttribute === "" ? fromDocument : fromAttribute;
  if (!title || (code !== "" && title.includes(code)) || /^(Google )?Meet$/.test(title)) return "";
  return title;
}

/** The meeting's title as the page shows it now, else the one read when the call began: Meet can
 * set its title after the call controls show. */
export function liveTitle(session: StoredSession): string {
  return meetingTitle(session.meeting_code) || session.title;
}

function readStored(): StoredSession | undefined {
  try {
    const parsed = storedSessionSchema.safeParse(
      JSON.parse(sessionStorage.getItem(TAB_SESSION_KEY) ?? "null"),
    );
    return parsed.success ? parsed.data : undefined;
  } catch {
    return undefined;
  }
}

function forgetStored(): void {
  try {
    sessionStorage.removeItem(TAB_SESSION_KEY);
  } catch {
    // Storage off for the site: a reload then starts a new session.
  }
}

/** One call in this tab, from its start or resume to its end. */
export class TabSession {
  readonly #session: StoredSession;
  readonly pageStartedMs: number;
  readonly #port: WorkerPort;
  readonly #captionKeys = new Set<string>();
  people = 0;
  /** When this page last sent a caption line of the call. Null before the first one. */
  lastCaptionMs: number | null = null;

  private constructor(session: StoredSession, port: WorkerPort) {
    this.#session = session;
    this.pageStartedMs = Date.now();
    this.#port = port;
  }

  /** Resumes the stored session of this meeting, or starts a new one with a call_started. */
  static begin(port: WorkerPort, nowMs: number): TabSession {
    const code = meetingCodeOfPath(location.pathname);
    const stored = readStored();
    if (stored?.meeting_code === code && nowMs - stored.last_seen_ms < RESUME_WINDOW_MS) {
      // The kept outbox goes out again with its numbers, so the next event follows the highest.
      const next_n = Math.max(stored.next_n, port.highestKept(stored.session_id) + 1);
      const resumed = new TabSession({ ...stored, next_n }, port);
      resumed.store(nowMs);
      port.post({ type: "resume", session_id: stored.session_id });
      return resumed;
    }
    const title = meetingTitle(code);
    const session: StoredSession = {
      session_id: crypto.randomUUID(),
      meeting_code: code,
      title,
      started_ms: nowMs,
      next_n: 1,
      last_seen_ms: nowMs,
      caption_lines: 0,
      chat_lines: 0,
      chat_ids: [],
    };
    const started = new TabSession(session, port);
    started.send(callStarted(nowMs, code, title));
    return started;
  }

  get sessionId(): string {
    return this.#session.session_id;
  }

  get session(): Readonly<StoredSession> {
    return this.#session;
  }

  store(nowMs: number): void {
    this.#session.last_seen_ms = nowMs;
    try {
      sessionStorage.setItem(TAB_SESSION_KEY, JSON.stringify(this.#session));
    } catch {
      // Storage off for the site: a reload then starts a new session.
    }
  }

  /**
   * Notes a chat message this session reads. Returns whether it is new: Meet replays the chat
   * after a reload, and the ids live in sessionStorage so the replay is known.
   */
  noteChat(messageId: string): boolean {
    const ids = this.#session.chat_ids;
    if (ids.includes(messageId)) return false;
    this.#session.chat_ids = [...ids, messageId].slice(-MAX_CHAT_IDS);
    this.store(Date.now());
    return true;
  }

  send(event: CallEvent): void {
    const n = this.#session.next_n;
    this.#count(event);
    this.#session.next_n = n + 1;
    this.store(Date.now());
    this.#port.sendEvent({ type: "event", session_id: this.sessionId, n, event });
  }

  /** `atMs` is when the end happened (the controls vanished), not when the tab noticed it. */
  end(reason: CallEndReason, atMs: number): void {
    this.send(callEnded(atMs, reason));
    forgetStored();
  }

  /** The worker ended the session while the page was away. */
  drop(): void {
    forgetStored();
  }

  #count(event: CallEvent): void {
    switch (event.kind) {
      case "caption": {
        this.lastCaptionMs = Date.now();
        const key = `${event.device_id}/${event.utterance_id}`;
        if (this.#captionKeys.has(key)) return;
        this.#captionKeys.add(key);
        this.#session.caption_lines += 1;
        return;
      }
      case "chat":
        // `noteChat` lets each message through once.
        this.#session.chat_lines += 1;
        return;
      case "roster":
        this.people = event.participants.length;
        return;
      case "call_started":
      case "call_ended":
      case "health":
      case "heartbeat":
      case "recording_stopped":
      case "recording_resumed":
        return;
    }
  }
}
