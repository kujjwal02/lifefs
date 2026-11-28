// Page hook. Runs in the Meet page (MAIN world) at document_start. It wraps RTCPeerConnection to
// read Meet's data channels and reads two Meet RPC responses through a fetch wrapper. It sends
// what it reads to the content script and takes its commands, both as CustomEvents. It makes no
// network requests of its own. The guard name is lifefs's own, so meeting-capture's extension in
// the same profile cannot stop this hook from installing.
import { CONTENT_EVENT, HOOK_GUARD, HOOK_READY_EVENT } from "../shared/names";
import {
  type ContentCommand,
  contentCommandSchema,
  type PageMessage,
  parseDetail,
  postToContent,
} from "../shared/page-messages";
import { MeetConnections } from "./meet-connections";
import { MeetReader } from "./meet-reader";
import { base64ToBytes } from "./wire-format";

const RPC_BASE = "https://meet.google.com/$rpc/google.rtc.meetings.v1.";
const SYNC_COLLECTIONS_URL = `${RPC_BASE}MeetingSpaceService/SyncMeetingSpaceCollections`;
const CREATE_MESSAGE_URL = `${RPC_BASE}MeetingMessageService/CreateMeetingMessage`;
const CREATE_DEVICE_URL = `${RPC_BASE}MeetingDeviceService/CreateMeetingDevice`;
const MAX_EARLY_MESSAGES = 2000;
const TELEMETRY_INTERVAL_MS = 1000;

/** Holds messages until the content script says it listens. */
class ContentLink {
  readonly #early: PageMessage[] = [];
  isListening = false;

  post(message: PageMessage): void {
    if (this.isListening) {
      postToContent(message);
    } else if (this.#early.length < MAX_EARLY_MESSAGES) {
      this.#early.push(message);
    }
  }

  /** Returns whether this was the first listen. */
  listen(): boolean {
    const isFirst = !this.isListening;
    this.isListening = true;
    if (isFirst) for (const message of this.#early.splice(0)) postToContent(message);
    return isFirst;
  }
}

function patchChannels(connections: MeetConnections): void {
  // eslint-disable-next-line @typescript-eslint/unbound-method -- kept unbound: the patch calls it with Meet's own `this`.
  const nativeCreate = RTCPeerConnection.prototype.createDataChannel;
  RTCPeerConnection.prototype.createDataChannel = function (
    this: RTCPeerConnection,
    label: string,
    init?: RTCDataChannelInit,
  ): RTCDataChannel {
    const channel = nativeCreate.call(this, label, init);
    try {
      connections.onChannel(this, channel);
    } catch {
      // Meet's own call must never fail because of the hook.
    }
    return channel;
  };
  // Turning Meet's captions off closes Meet's caption channel, and Meet then stops streaming
  // captions to this browser. Keeping that channel open keeps captions coming with CC off.
  // eslint-disable-next-line @typescript-eslint/unbound-method -- kept unbound: the patch calls it with Meet's own `this`.
  const nativeClose = RTCDataChannel.prototype.close;
  RTCDataChannel.prototype.close = function (this: RTCDataChannel): void {
    const isMeetCaptionChannel =
      (this.label === "captions" || this.label === "captions_v2") && !connections.isOwn(this);
    if (isMeetCaptionChannel) {
      const attributes = connections.telemetry.channelOptionAttributes(this);
      connections.telemetry.noteEvent("meet.caption.channel.close_blocked", attributes);
      return;
    }
    nativeClose.call(this);
  };
}

function wrapPeerConnection(connections: MeetConnections): void {
  const Native = window.RTCPeerConnection;
  const Wrapped = new Proxy(Native, {
    construct(target, args, newTarget): object {
      const connection: unknown = Reflect.construct(target, args, newTarget);
      if (!(connection instanceof Native)) throw new TypeError("RTCPeerConnection failed");
      connection.addEventListener("datachannel", (event) => {
        connections.onChannel(connection, event.channel);
      });
      connection.addEventListener("connectionstatechange", () => {
        connections.onConnectionState(connection);
      });
      return connection;
    },
  });
  window.RTCPeerConnection = Wrapped;
}

function requestUrl(input: RequestInfo | URL): string {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.href;
  return input.url;
}

function readResponseText(response: Promise<Response>, handle: (text: string) => void): void {
  response
    .then((answer) => answer.clone().text())
    .then(handle)
    .catch(() => undefined);
}

function noteRequest(reader: MeetReader, url: string, init: RequestInit | undefined): void {
  if (url !== SYNC_COLLECTIONS_URL) return;
  const body = init?.body;
  if (typeof body === "string") reader.noteSelfDevice(body);
  else if (body instanceof Uint8Array) reader.noteSelfDevice(body);
  else if (body instanceof ArrayBuffer) reader.noteSelfDevice(new Uint8Array(body));
}

function wrapFetch(reader: MeetReader): void {
  // eslint-disable-next-line @typescript-eslint/unbound-method -- kept unbound: the patch calls it with Meet's own `this`.
  const nativeFetch = window.fetch;
  window.fetch = function (input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
    const response = nativeFetch.call(this, input, init);
    try {
      const url = requestUrl(input);
      noteRequest(reader, url, init);
      if (url === SYNC_COLLECTIONS_URL) {
        readResponseText(response, (text) => {
          reader.syncCollectionsResponse(text);
        });
      } else if (url === CREATE_MESSAGE_URL) {
        readResponseText(response, (text) => {
          reader.createMessageResponse(text);
        });
      } else if (url === CREATE_DEVICE_URL) {
        readResponseText(response, (text) => {
          reader.noteSelfDevice(base64ToBytes(text));
        });
      }
    } catch {
      // Meet's request must never fail because of the hook.
    }
    return response;
  };
}

function onCommand(
  command: ContentCommand,
  link: ContentLink,
  connections: MeetConnections,
  reader: MeetReader,
) {
  switch (command.t) {
    case "snapshot": {
      const build: unknown = Reflect.get(Reflect.get(window, "WIZ_global_data") ?? {}, "cfb2h");
      const meetBuild = typeof build === "string" ? build : null;
      link.post({ t: "page_snapshot", page: { ...connections.snapshot(), meet_build: meetBuild } });
      return;
    }
    case "debug_mode":
      connections.telemetry.debugModeUntilMs = command.until_ms;
      return;
    case "reopen_caption_channels":
      connections.reopenOwnCaptionChannels();
      return;
    case "listen": {
      // A content script that starts after the hook gets the early messages once and the
      // current roster again.
      link.listen();
      connections.postHookState();
      const roster = reader.lastRoster();
      if (roster) link.post({ t: "reading", reading: roster });
      return;
    }
  }
}

function postTelemetry(link: ContentLink, connections: MeetConnections): void {
  // Early messages wait for the content script; telemetry posts would push them out.
  if (!link.isListening) return;
  if (!connections.hasMeetingConnection() && connections.telemetry.hasNothing) return;
  link.post({ t: "telemetry", at_ms: Date.now(), ...connections.telemetry.takePost() });
}

function install(): void {
  const link = new ContentLink();
  const reader = new MeetReader({
    now: () => Date.now(),
    emit: (reading) => {
      link.post({ t: "reading", reading });
    },
    notice: (notice) => {
      link.post({ t: "notice", notice });
    },
  });
  const connections = new MeetConnections(
    reader,
    (message) => {
      link.post(message);
    },
    {
      // eslint-disable-next-line @typescript-eslint/unbound-method -- kept unbound: the patch calls it with Meet's own `this`.
      createDataChannel: RTCPeerConnection.prototype.createDataChannel,
      // eslint-disable-next-line @typescript-eslint/unbound-method -- kept unbound: the patch calls it with Meet's own `this`.
      close: RTCDataChannel.prototype.close,
    },
  );
  patchChannels(connections);
  wrapPeerConnection(connections);
  wrapFetch(reader);
  setInterval(() => {
    connections.noteMeetingConnectionState();
    postTelemetry(link, connections);
  }, TELEMETRY_INTERVAL_MS);
  document.addEventListener(CONTENT_EVENT, (event) => {
    const command = parseDetail(event, contentCommandSchema);
    if (command) onCommand(command, link, connections, reader);
  });
  // The content script may have loaded first and missed nothing but this signal.
  document.dispatchEvent(new CustomEvent(HOOK_READY_EVENT));
}

if (Reflect.get(window, HOOK_GUARD) !== true) {
  Reflect.set(window, HOOK_GUARD, true);
  install();
}
