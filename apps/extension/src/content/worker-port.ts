// The content script's port to the service worker. Event messages stay in an outbox until the
// worker says it stored them, and go again after a reconnect. The outbox is kept in the tab's
// sessionStorage too, one key per event, so a reload during a worker outage loses no numbered
// event. Everything else is sent once.
import { TAB_OUTBOX_PREFIX, TAB_PORT_NAME } from "../shared/names";
import {
  type EventMessage,
  eventMessageSchema,
  type TabToWorker,
  type WorkerToTab,
  workerToTabSchema,
} from "../shared/tab-messages";

// Past this many unstored events the oldest goes. The worker sees the seq gap on the next
// event it stores and records a seq_gap fault, so the loss is never silent.
const MAX_OUTBOX = 5000;

const outboxKey = (message: EventMessage): string =>
  `${TAB_OUTBOX_PREFIX}${message.session_id}:${String(message.n)}`;

function keep(message: EventMessage): void {
  try {
    sessionStorage.setItem(outboxKey(message), JSON.stringify(message));
  } catch {
    // Storage full or off for the site: the event stays in memory and a reload loses it. The
    // worker then records the seq gap.
  }
}

function forget(message: EventMessage): void {
  try {
    sessionStorage.removeItem(outboxKey(message));
  } catch {
    // Storage off for the site: nothing was kept.
  }
}

/** The events an earlier page of this tab sent and the worker had not stored, oldest first. */
function keptEvents(): EventMessage[] {
  const kept: EventMessage[] = [];
  try {
    for (let index = 0; index < sessionStorage.length; index += 1) {
      const key = sessionStorage.key(index);
      if (!key?.startsWith(TAB_OUTBOX_PREFIX)) continue;
      const parsed = eventMessageSchema.safeParse(
        JSON.parse(sessionStorage.getItem(key) ?? "null"),
      );
      if (parsed.success) kept.push(parsed.data);
      else sessionStorage.removeItem(key);
    }
  } catch {
    return kept;
  }
  return kept.sort((a, b) => a.session_id.localeCompare(b.session_id) || a.n - b.n);
}

export class WorkerPort {
  readonly #outbox: EventMessage[] = keptEvents();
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
    keep(message);
    if (this.#outbox.length > MAX_OUTBOX) {
      const dropped = this.#outbox.shift();
      if (dropped) forget(dropped);
    }
    this.post(message);
  }

  /** The highest event number kept unstored for the session, or 0. */
  highestKept(sessionId: string): number {
    let highest = 0;
    for (const queued of this.#outbox) {
      if (queued.session_id === sessionId) highest = Math.max(highest, queued.n);
    }
    return highest;
  }

  /** Drops every unstored event of the session: the host refuses all of them. */
  dropSession(sessionId: string): void {
    this.noteStored(sessionId, Number.POSITIVE_INFINITY);
  }

  /** Drops the events the worker stored: every one of the session up to n. */
  noteStored(sessionId: string, n: number): void {
    for (let index = this.#outbox.length - 1; index >= 0; index -= 1) {
      const queued = this.#outbox[index];
      if (queued?.session_id === sessionId && queued.n <= n) {
        this.#outbox.splice(index, 1);
        forget(queued);
      }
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
