// The worker's native messaging port to the desktop app (host `app.lifefs.host`). Runs the
// native link lifecycle, sends `hello`, parses what the app sends, and keeps the link status in
// session storage for the popup and the toolbar.
import {
  type AppMessage,
  appMessageSchema,
  hostGreetingSchema,
  type LinkStatus,
  linkStatusSchema,
} from "../shared/native-messages";
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import { PROTOCOL_VERSION } from "../gen/ProtocolVersion";
import { HOST_NAME } from "../shared/names";
import { LINK_KEY } from "../shared/worker-state";
import { extensionBrowser } from "./browser-brand";
import { noteError } from "./error-log";
import {
  initialLink,
  type LinkEffect,
  type LinkEvent,
  type NativeLink,
  stepLink,
} from "./native-link";

const ACK_NOTE_EVERY_MS = 1000;
const UNREACHABLE_NOTICE = "lifefs-meet-app-unreachable";

export interface NativeHandlers {
  /** The open session ids, for hello. */
  readonly openSessionIds: () => Promise<string[]>;
  /** Whether a port is worth holding: unacked events, open sessions or an open popup. */
  readonly hasWork: () => Promise<boolean>;
  readonly onMessage: (message: AppMessage) => void;
  /** The host speaks another protocol and closed the port. `folderVersion` is the version of the
   * extension folder the app copied, when the host sent it. */
  readonly onProtocolMismatch: (folderVersion: string | null | undefined) => void;
  /** The link changed between reachable and not. */
  readonly onLinkChanged: (status: LinkStatus) => void;
}

type StatusCopy =
  | { readonly kind: "unread" }
  | { readonly kind: "read"; readonly status: LinkStatus | undefined };

export class NativeConnection {
  #link: NativeLink<chrome.runtime.Port> = initialLink;
  #retryTimer: ReturnType<typeof setTimeout> | undefined;
  #status: StatusCopy = { kind: "unread" };
  readonly #handlers: NativeHandlers;

  constructor(handlers: NativeHandlers) {
    this.#handlers = handlers;
  }

  get isWelcomed(): boolean {
    return this.#link.kind === "welcomed";
  }

  /** Posts a control message to the app when welcomed. Returns whether it went. */
  send(message: object): boolean {
    if (this.#link.kind !== "welcomed") return false;
    return this.#post(this.#link.port, message);
  }

  /**
   * Posts a new tab event once the port replayed the older ones. Returns whether it went; one that
   * did not stays unacked in storage and goes out with the next replay.
   */
  sendEvent(message: object): boolean {
    if (this.#link.kind !== "welcomed" || this.#link.events !== "in_order") return false;
    return this.#post(this.#link.port, message);
  }

  /** Posts every unacked event, oldest first, then lets new events through. Run it serially. */
  replay(messages: readonly object[]): void {
    if (this.#link.kind !== "welcomed") return;
    const port = this.#link.port;
    for (const message of messages) if (!this.#post(port, message)) return;
    this.#apply({ kind: "replayed" });
  }

  #post(port: chrome.runtime.Port, message: object): boolean {
    try {
      port.postMessage(message);
      return true;
    } catch {
      this.#apply({ kind: "lost" });
      return false;
    }
  }

  /** Opens the port when there is work and no port or retry is pending. */
  async ensure(): Promise<void> {
    if (this.#link.kind !== "closed") return;
    if (!(await this.#handlers.hasWork())) return;
    const sessions = await this.#handlers.openSessionIds();
    // Another caller may have connected during the awaits.
    if (!this.#isClosed()) return;
    this.#connect(sessions);
  }

  /**
   * Opens the port even with no work, so the host records a hello and the desktop knows the
   * extension is there. The welcome's idle check closes it again.
   */
  async checkIn(): Promise<void> {
    if (this.#link.kind !== "closed") return;
    const sessions = await this.#handlers.openSessionIds();
    if (!this.#isClosed()) return;
    this.#connect(sessions);
  }

  async closeIfIdle(): Promise<void> {
    if (this.#link.kind === "closed" || this.#link.kind === "retry_wait") return;
    if (await this.#handlers.hasWork()) return;
    this.#apply({ kind: "idle" });
  }

  /** Notes when the app last acked, at most once a second. */
  async noteAck(): Promise<void> {
    if (this.#link.kind !== "welcomed") return;
    const status = await this.#currentStatus();
    const nowMs = Date.now();
    if (status?.kind === "connected" && nowMs - status.last_ack_ms < ACK_NOTE_EVERY_MS) return;
    await this.#storeStatus({
      kind: "connected",
      app_version: this.#link.appVersion,
      last_ack_ms: nowMs,
    });
  }

  #connect(sessions: string[]): void {
    let port: chrome.runtime.Port;
    try {
      port = chrome.runtime.connectNative(HOST_NAME);
    } catch (error) {
      console.warn("lifefs-meet: connectNative failed:", error);
      void noteError({ kind: "native_connect_failed" });
      this.#apply({ kind: "open_failed" });
      return;
    }
    this.#apply({ kind: "opened", port });
    if (!this.#isCurrent(port)) return;
    port.onMessage.addListener((raw: unknown) => {
      this.#onPortMessage(port, raw);
    });
    port.onDisconnect.addListener(() => {
      console.warn(
        "lifefs-meet: native port closed:",
        chrome.runtime.lastError?.message ?? "no error",
      );
      if (!this.#isCurrent(port)) return;
      void noteError({ kind: "native_port_closed" });
      this.#apply({ kind: "lost" });
    });
    const hello: ExtensionMessage = {
      type: "hello",
      protocol: PROTOCOL_VERSION,
      extension_version: chrome.runtime.getManifest().version,
      sessions,
      browser: extensionBrowser(),
    };
    port.postMessage(hello);
  }

  #isClosed(): boolean {
    return this.#link.kind === "closed";
  }

  #isCurrent(port: chrome.runtime.Port): boolean {
    return (
      (this.#link.kind === "connecting" || this.#link.kind === "welcomed") &&
      this.#link.port === port
    );
  }

  #onPortMessage(port: chrome.runtime.Port, raw: unknown): void {
    if (!this.#isCurrent(port)) return;
    // A host on another version cannot take this extension's frames and may send ones it cannot
    // read, so the port closes before any of them cross. An older host welcomes with its own
    // version; a newer host says so and ends. Its greeting is read by the fields every version
    // sends, since the full schema is this version's.
    const greeting = hostGreetingSchema.safeParse(raw);
    if (greeting.success) {
      const hello = greeting.data;
      const hostProtocol = hello.type === "welcome" ? hello.protocol : hello.host_protocol;
      if (hostProtocol !== PROTOCOL_VERSION) {
        console.warn("lifefs-meet: the desktop app speaks protocol", hostProtocol);
        void noteError({ kind: "native_protocol_mismatch" });
        port.disconnect();
        this.#apply({ kind: "protocol_mismatch", hostProtocol });
        if (hello.type === "protocol_mismatch")
          this.#handlers.onProtocolMismatch(hello.folder_version);
        return;
      }
    }
    const parsed = appMessageSchema.safeParse(raw);
    if (!parsed.success) return;
    const message = parsed.data;
    if (message.type === "welcome")
      this.#apply({ kind: "welcomed", appVersion: message.app_version });
    if (message.type === "app_unavailable") {
      console.warn("lifefs-meet: the desktop app did not start");
      void noteError({ kind: "app_unavailable" });
      port.disconnect();
      this.#apply({ kind: "lost" });
    }
    this.#handlers.onMessage(message);
  }

  #apply(event: LinkEvent<chrome.runtime.Port>): void {
    const previous = this.#link;
    const step = stepLink(previous, event);
    this.#link = step.link;
    for (const effect of step.effects) this.#run(effect, previous, event);
    if (event.kind === "opened" && previous.kind === "closed") void this.#noteConnecting();
  }

  #run(
    effect: LinkEffect,
    previous: NativeLink<chrome.runtime.Port>,
    event: LinkEvent<chrome.runtime.Port>,
  ): void {
    switch (effect.kind) {
      case "schedule_retry":
        clearTimeout(this.#retryTimer);
        this.#retryTimer = setTimeout(() => {
          this.#retryTimer = undefined;
          this.#apply({ kind: "retry_due" });
          void this.ensure();
        }, effect.delayMs);
        return;
      case "note_reachable":
        void this.#storeStatus({
          kind: "connected",
          app_version: effect.appVersion,
          last_ack_ms: Date.now(),
        });
        void chrome.notifications.clear(UNREACHABLE_NOTICE);
        return;
      case "note_not_reachable":
        void this.#noteNotReachable();
        return;
      case "note_protocol_mismatch":
        void this.#storeStatus({
          kind: "protocol_mismatch",
          host_protocol: effect.hostProtocol,
          extension_protocol: PROTOCOL_VERSION,
        });
        return;
      case "disconnect_opened":
        if (event.kind === "opened") event.port.disconnect();
        return;
      case "disconnect":
        if (previous.kind === "welcomed" || previous.kind === "connecting")
          previous.port.disconnect();
        this.#status = { kind: "read", status: undefined };
        void chrome.storage.session.remove(LINK_KEY);
        return;
    }
  }

  // A retry during an outage keeps "not reachable" and its start time.
  async #noteConnecting(): Promise<void> {
    const kind = (await this.#currentStatus())?.kind;
    if (kind === "not_reachable" || kind === "protocol_mismatch") return;
    await this.#storeStatus({ kind: "connecting" });
  }

  async #noteNotReachable(): Promise<void> {
    // Once per outage, and only with a call to lose.
    if ((await this.#currentStatus())?.kind === "not_reachable") return;
    await this.#storeStatus({ kind: "not_reachable", since_ms: Date.now() });
    if (!(await this.#handlers.hasWork())) return;
    await chrome.notifications.create(UNREACHABLE_NOTICE, {
      type: "basic",
      iconUrl: "icons/extension-128.png",
      title: "lifefs is not running",
      message: "The lifefs Meet extension keeps this call's lines until the desktop app starts.",
    });
  }

  // Session storage outlives a stopped worker; the copy here saves a read per ack.
  async #currentStatus(): Promise<LinkStatus | undefined> {
    if (this.#status.kind === "unread") {
      const stored = await chrome.storage.session.get(LINK_KEY);
      const parsed = linkStatusSchema.safeParse(stored[LINK_KEY]);
      this.#status = { kind: "read", status: parsed.success ? parsed.data : undefined };
    }
    return this.#status.status;
  }

  async #storeStatus(status: LinkStatus): Promise<void> {
    const previous = await this.#currentStatus();
    this.#status = { kind: "read", status };
    await chrome.storage.session.set({ [LINK_KEY]: status });
    if (previous?.kind !== status.kind) this.#handlers.onLinkChanged(status);
  }
}
