// The worker's in-memory parts, shared by its modules. Chrome may stop the worker at any time;
// nothing here outlives that, and storage holds everything that must.
import { LINK_KEY, readSessionValue } from "../shared/worker-state";
import { linkStatusSchema, type LinkStatus } from "../shared/native-messages";
import type { WorkerToTab } from "../shared/tab-messages";
import type { NativeConnection } from "./native-port";
import { hasOpenSessions } from "./session-book";
import { readBook, unackedCounts } from "./worker-storage";
import { needsClickTabId, recordingTabId } from "../tab-video/capture-driver";
import { liveAppCalls, msUntilAppSilent, readCallStatus } from "./call-status";
import { readCaptionLooks } from "./caption-looks";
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

async function readLink(): Promise<LinkStatus | undefined> {
  return readSessionValue(LINK_KEY, linkStatusSchema);
}

// The one redraw due when the newest status turns silent. Every redraw runs on the chain and
// replaces it, so two statuses cannot leave two timers.
let appSilenceTimer: ReturnType<typeof setTimeout> | undefined;

/** Redraws the toolbar, and again once the app's newest status turns silent, so a quit app's
 * problem leaves the toolbar without waiting for an unrelated event. A timer, not `chrome.alarms`:
 * Chrome delays an alarm to at least 30 s, which would keep the problem 20 s past the 10 s limit.
 * The timer cannot be lost: Chrome keeps the worker awake 30 s after the event that stored the
 * status, and a worker that starts later redraws at load. Call it on the serial chain. */
export async function refreshLooks(): Promise<void> {
  const status = await readCallStatus();
  const nowMs = Date.now();
  await showLooks(await readBook(), await readLink(), {
    clickTabId: await needsClickTabId(),
    recordingTabId: await recordingTabId(),
    captionLooks: await readCaptionLooks(),
    appCalls: liveAppCalls(status, nowMs),
  });
  clearTimeout(appSilenceTimer);
  const waitMs = msUntilAppSilent(status, nowMs);
  if (waitMs === undefined) return;
  appSilenceTimer = setTimeout(() => {
    serially(refreshLooks);
  }, waitMs);
}
