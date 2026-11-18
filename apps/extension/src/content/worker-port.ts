// The content script's port to the service worker. Event messages stay in a small outbox until
// the worker says it stored them, and go again after a reconnect. Everything else is sent once.
import { TAB_PORT_NAME } from "../shared/names";
import {
  type EventMessage,
  type TabToWorker,
  type WorkerToTab,
  workerToTabSchema,
} from "../shared/tab-messages";

const MAX_OUTBOX = 5000;

export class WorkerPort {
  readonly #outbox: EventMessage[] = [];
  readonly #onMessage: (message: WorkerToTab) => void;
  readonly #onContextLost: () => void;
  #port: chrome.runtime.Port | undefined;
  #isContextValid = true;

  constructor(onMessage: (message: WorkerToTab) => void, onContextLost: () => void) {
    this.#onMessage = onMessage;
    this.#onContextLost = onContextLost;
  }

  get isConnected(): boolean {
    return this.#port !== undefined;
  }

  /** Connects when no port is open. resumeSessionId names the tab's open session, if any. */
  connect(resumeSessionId: string | undefined): void {
    if (this.#port || !this.#isContextValid) return;
    try {
      this.#port = chrome.runtime.connect({ name: TAB_PORT_NAME });
    } catch {
      this.loseContext();
      return;
    }
    this.#port.onMessage.addListener((raw: unknown) => {
      const parsed = workerToTabSchema.safeParse(raw);
      if (parsed.success) this.#onMessage(parsed.data);
    });
    this.#port.onDisconnect.addListener(() => {
      // Reading lastError marks it handled, so Chrome logs no "unchecked" error.
      console.debug("lifefs-meet: worker port closed:", chrome.runtime.lastError?.message ?? "");
      this.#port = undefined;
    });
    if (resumeSessionId !== undefined) this.post({ type: "resume", session_id: resumeSessionId });
    for (const message of this.#outbox) this.post(message);
  }

  /** Sends an event and keeps it until the worker stores it. */
  sendEvent(message: EventMessage): void {
    this.#outbox.push(message);
    if (this.#outbox.length > MAX_OUTBOX) this.#outbox.shift();
    this.post(message);
  }

  /** Drops the events the worker stored: every one of the session up to n. */
  noteStored(sessionId: string, n: number): void {
    for (let index = this.#outbox.length - 1; index >= 0; index -= 1) {
      const queued = this.#outbox[index];
      if (queued?.session_id === sessionId && queued.n <= n) this.#outbox.splice(index, 1);
    }
  }

  post(message: TabToWorker): void {
    if (!this.#port) return;
    try {
      this.#port.postMessage(message);
    } catch {
      this.#port = undefined;
    }
  }

  /** The extension was reloaded or removed: this copy of the script can no longer reach it. */
  loseContext(): void {
    if (!this.#isContextValid) return;
    this.#isContextValid = false;
    this.#port = undefined;
    this.#onContextLost();
  }

  get isContextValid(): boolean {
    return this.#isContextValid;
  }
}
