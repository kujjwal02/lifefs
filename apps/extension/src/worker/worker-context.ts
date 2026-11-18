// The worker's in-memory parts, shared by its modules. Chrome may stop the worker at any time;
// nothing here outlives that, and storage holds everything that must.
import { LINK_KEY } from "../shared/worker-state";
import { linkStatusSchema, type LinkStatus } from "../shared/native-messages";
import type { WorkerToTab } from "../shared/tab-messages";
import type { NativeConnection } from "./native-port";
import { hasOpenSessions, type SessionBook } from "./session-book";
import { readBook, readSessionValue, unackedCounts } from "./worker-storage";
import { showLooks } from "./toolbar";

// Every storage change and native send runs on this chain, so seq order holds on the wire.
let chain: Promise<unknown> = Promise.resolve();
export function serially(task: () => Promise<void>): void {
  const run = chain.then(task);
  chain = run.catch((error: unknown) => {
    console.error("lifefs-meet:", error);
  });
}

export class TabPorts {
  readonly #ports = new Map<number, chrome.runtime.Port>();

  set(tabId: number, port: chrome.runtime.Port): void {
    this.#ports.set(tabId, port);
  }

  /** Returns whether the port was the tab's current one. */
  forget(tabId: number, port?: chrome.runtime.Port): boolean {
    if (port !== undefined && this.#ports.get(tabId) !== port) return false;
    this.#ports.delete(tabId);
    return true;
  }

  tell(tabId: number, message: WorkerToTab): void {
    tellPort(this.#ports.get(tabId), message);
  }

  ports(): IterableIterator<chrome.runtime.Port> {
    return this.#ports.values();
  }

  tellAll(message: WorkerToTab): void {
    for (const port of this.#ports.values()) tellPort(port, message);
  }
}

export function tellPort(port: chrome.runtime.Port | undefined, message: object): void {
  try {
    port?.postMessage(message);
  } catch {
    // The page went away; its port's disconnect handler cleans up.
  }
}

// The pages_away list last sent on this port, as JSON; reset on each welcome.
let sentPagesAway = "";

export function forgetSentPagesAway(): void {
  sentPagesAway = "";
}

/** Tells the app which sessions wait for their page to come back, so it does not take a
 * reloading tab for a call that stopped. */
export function sendPagesAway(context: WorkerContext, book: SessionBook): void {
  const sessionIds = Object.entries(book.sessions)
    .flatMap(([sessionId, session]) => (session.phase === "away" ? [sessionId] : []))
    .sort();
  const key = JSON.stringify(sessionIds);
  if (key === sentPagesAway) return;
  if (context.native.send({ type: "pages_away", session_ids: sessionIds })) sentPagesAway = key;
}

export interface WorkerContext {
  readonly tabs: TabPorts;
  readonly popups: Set<chrome.runtime.Port>;
  readonly native: NativeConnection;
}

/** Whether a native port is worth holding: an open popup, unacked events or an open session. */
export async function hasWork(popups: ReadonlySet<chrome.runtime.Port>): Promise<boolean> {
  if (popups.size > 0) return true;
  if ((await unackedCounts()).size > 0) return true;
  return hasOpenSessions(await readBook());
}

export async function readLink(): Promise<LinkStatus | undefined> {
  return readSessionValue(LINK_KEY, linkStatusSchema);
}

export async function refreshLooks(): Promise<void> {
  await showLooks(await readBook(), await readLink());
}
