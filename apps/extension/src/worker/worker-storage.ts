// The worker's storage. Chrome may stop the worker at any time, so every piece of state that
// matters lives here, and what comes back is parsed before use.
//
// chrome.storage.local:
//   sessions            the session book
//   q:<session>:<seq>   an event message waiting for the app's ack
//   settings            the app's Meet settings, which the content script reads
//   reloaded_for        the folder version the extension last reloaded itself for
// chrome.storage.session (cleared when the browser quits):
//   link                the native link as the popup shows it
//   debugModeUntil      the end of the app's debug mode, RFC 3339 UTC
//   appearance          the app's appearance setting
import { z } from "zod";
import { noteError } from "./error-log";
import { callEventSchema } from "../shared/tab-messages";
import { type QueuedEvent, type SessionBook, emptyBook } from "./session-book";

const QUEUE_PREFIX = "q:";
/** The chrome.storage.local key of the session book. Tab video follows its changes. */
export const BOOK_KEY = "sessions";

const recordingSchema = z.union(
  [
    z.object({ kind: z.literal("capturing") }),
    z.object({ kind: z.literal("stopped"), stoppedAtMs: z.number() }),
    z.object({ kind: z.literal("declined") }),
    z.object({ kind: z.literal("unjudged") }),
    // A book from an older build, whose desktop Pause held a live call. The host's outbox
    // upgrade declines a call that started in that pause, so its next event is refused and the
    // worker marks it declined then. A call that started before the pause records.
    z.object({ kind: z.literal("paused") }).transform(() => ({ kind: "capturing" as const })),
  ],
  { error: "recording.kind must be one of: capturing, stopped, declined, unjudged" },
);

const sessionSchema = z.discriminatedUnion("phase", [
  z.object({
    phase: z.literal("attached"),
    tabId: z.number(),
    // A book stored before the page was tracked: the tab showed the call.
    page: z
      .union([
        z.object({ kind: z.literal("shown") }),
        z.object({ kind: z.literal("unloading"), callSeenAtMs: z.number() }),
        // A book stored before the time was kept. A guessed time would move on every read and
        // the end would never fall due, so the page reads as shown, with no due time.
        z.object({ kind: z.literal("unloading") }).transform(() => ({ kind: "shown" as const })),
        z.object({ kind: z.literal("removed"), removedAtMs: z.number() }),
      ])
      .default({ kind: "shown" }),
    // A book stored before the time was kept: the tab was heard about now. Only a missing tab
    // reads it, and that step stores the book, so the guess is taken once.
    lastHeardAtMs: z.number().default(() => Date.now()),
    lastSeq: z.number(),
    recording: recordingSchema,
    // A book stored before stop request ids has none applied.
    stopRequestId: z.number().default(0),
  }),
  z.object({
    phase: z.literal("away"),
    tab: z.discriminatedUnion("kind", [
      z.object({ kind: z.literal("known"), tabId: z.number() }),
      z.object({ kind: z.literal("lost") }),
    ]),
    awayAtMs: z.number(),
    // A book stored before causes: no `unloading` was seen, so a later removal is a drop.
    cause: z.enum(["unloaded", "lost"]).default("lost"),
    lastSeq: z.number(),
    recording: recordingSchema,
    // A book stored before stop request ids has none applied.
    stopRequestId: z.number().default(0),
  }),
  z
    .object({
      phase: z.literal("ended"),
      lastSeq: z.number(),
      // A book stored before tab numbers were kept apart: its `lastSeq` is the safe floor.
      lastTabN: z.number().optional(),
      endedAtMs: z.number(),
    })
    .transform(({ lastTabN, ...ended }) => ({ ...ended, lastTabN: lastTabN ?? ended.lastSeq })),
]);

const bookSchema = z.object({ sessions: z.record(z.string(), sessionSchema) });

// Compile-time check, both ways: every book the worker writes parses back, so a state added to
// the book's types cannot be missing here and invalidate the stored book.
export const bookParses = (book: SessionBook): z.infer<typeof bookSchema> => book;
export const parsedBookFits = (book: z.infer<typeof bookSchema>): SessionBook => book;

export const queuedEventSchema = z.object({
  type: z.literal("event"),
  seq: z.number(),
  session_id: z.string(),
  event: callEventSchema,
});

const queueKey = (sessionId: string, seq: number) => `${QUEUE_PREFIX}${sessionId}:${String(seq)}`;

export async function readBook(): Promise<SessionBook> {
  const stored = await chrome.storage.local.get(BOOK_KEY);
  const parsed = bookSchema.safeParse(stored[BOOK_KEY]);
  if (parsed.success) return parsed.data;
  if (stored[BOOK_KEY] !== undefined) {
    console.error("lifefs-meet: stored session book is invalid:", z.prettifyError(parsed.error));
    await noteError({ kind: "session_book_invalid" });
  }
  return emptyBook;
}

/** The book and its queued events land in one write, so a stop between them loses nothing. */
export async function commit(book: SessionBook, queued: readonly QueuedEvent[]): Promise<void> {
  const messages = Object.fromEntries(queued.map((m) => [queueKey(m.session_id, m.seq), m]));
  await chrome.storage.local.set({ [BOOK_KEY]: book, ...messages });
}

/** Returns the acked event, or undefined when it was already gone. */
export async function removeAcked(
  sessionId: string,
  seq: number,
): Promise<QueuedEvent | undefined> {
  const key = queueKey(sessionId, seq);
  const stored = await chrome.storage.local.get(key);
  await chrome.storage.local.remove(key);
  const parsed = queuedEventSchema.safeParse(stored[key]);
  return parsed.success ? parsed.data : undefined;
}

/** Forgets every event of the session still waiting for its ack. */
export async function removeQueued(sessionId: string): Promise<void> {
  const prefix = `${QUEUE_PREFIX}${sessionId}:`;
  const keys = await chrome.storage.local.getKeys();
  await chrome.storage.local.remove(keys.filter((key) => key.startsWith(prefix)));
}

/** Every event still waiting for its ack, by session and then seq. */
export async function unacked(): Promise<QueuedEvent[]> {
  const stored = await chrome.storage.local.get(null);
  const queued: QueuedEvent[] = [];
  // An event no schema of this build reads (a kind an older build sent) can never go, and its key
  // would keep the native port open for good.
  const unreadable: string[] = [];
  for (const [key, message] of Object.entries(stored)) {
    if (!key.startsWith(QUEUE_PREFIX)) continue;
    const parsed = queuedEventSchema.safeParse(message);
    if (parsed.success) queued.push(parsed.data);
    else unreadable.push(key);
  }
  if (unreadable.length > 0) {
    console.warn("lifefs-meet: dropped unreadable queued events:", unreadable.length);
    await chrome.storage.local.remove(unreadable);
  }
  return queued.sort((a, b) => a.session_id.localeCompare(b.session_id) || a.seq - b.seq);
}

/** Unacked events per session, counted from the keys alone. */
export async function unackedCounts(): Promise<Map<string, number>> {
  const keys = await chrome.storage.local.getKeys();
  const counts = new Map<string, number>();
  for (const key of keys) {
    if (!key.startsWith(QUEUE_PREFIX)) continue;
    const sessionId = key.slice(QUEUE_PREFIX.length, key.lastIndexOf(":"));
    counts.set(sessionId, (counts.get(sessionId) ?? 0) + 1);
  }
  return counts;
}

export async function readSessionValue<T>(
  key: string,
  schema: z.ZodType<T>,
): Promise<T | undefined> {
  const stored = await chrome.storage.session.get(key);
  const parsed = schema.safeParse(stored[key]);
  return parsed.success ? parsed.data : undefined;
}

export async function readLocalValue<T>(key: string, schema: z.ZodType<T>): Promise<T | undefined> {
  const stored = await chrome.storage.local.get(key);
  const parsed = schema.safeParse(stored[key]);
  return parsed.success ? parsed.data : undefined;
}
