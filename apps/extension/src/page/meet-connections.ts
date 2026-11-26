// The Meet page's peer connections as the hook sees them. It reads Meet's data channels, picks the
// meeting's connection (the one that carries "collections"), and opens its own captions and
// captions_v2 channels on it after Meet's own captions_v2. Meet then streams captions to them.
import type { MeetingConnection, PageMessage, ReadLabel } from "../shared/page-messages";
import { readLabel } from "../shared/page-messages";
import { CaptionTelemetry, type ChannelStats } from "./caption-telemetry";
import type { MeetReader } from "./meet-reader";

const CAPTION_LABELS: readonly string[] = ["captions", "captions_v2"];
const REOPEN_ATTEMPTS = 5;
const REOPEN_DELAY_MS = 2000;
// Meet's own captions_v2 normally exists before "collections". Builds with no such channel wait
// this long before the hook opens its own.
const MEET_CAPTION_CHANNEL_WAIT_MS = 3000;
// Data channels a snapshot lists, newest last.
const SNAPSHOT_CHANNELS = 30;

interface SeenChannel {
  readonly label: string;
  readonly isOwn: boolean;
  channel: RTCDataChannel | undefined;
}

/** The connection that carries the meeting, or how the hook lost the last one. */
type Meeting =
  | { readonly kind: "none" }
  | { readonly kind: "live"; readonly connection: RTCPeerConnection }
  | { readonly kind: "closed" }
  | { readonly kind: "failed" };

export interface NativeChannelCalls {
  readonly createDataChannel: RTCPeerConnection["createDataChannel"];
  readonly close: RTCDataChannel["close"];
}

async function frameBytes(data: unknown): Promise<Uint8Array | undefined> {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data))
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  if (data instanceof Blob) return new Uint8Array(await data.arrayBuffer());
  return undefined;
}

export class MeetConnections {
  readonly telemetry: CaptionTelemetry;
  readonly #reader: MeetReader;
  readonly #post: (message: PageMessage) => void;
  readonly #native: NativeChannelCalls;
  readonly #ownChannels = new WeakSet<RTCDataChannel>();
  readonly #watchedChannels = new WeakSet<RTCDataChannel>();
  readonly #withMeetChannel = new WeakSet<RTCPeerConnection>();
  readonly #withOwnChannels = new WeakSet<RTCPeerConnection>();
  readonly #seenChannels: SeenChannel[] = [];
  #meeting: Meeting = { kind: "none" };
  #adoptedAtMs = 0;
  #captionChannelsOpenedAtMs: number | undefined;

  constructor(
    reader: MeetReader,
    post: (message: PageMessage) => void,
    native: NativeChannelCalls,
  ) {
    this.#reader = reader;
    this.#post = post;
    this.#native = native;
    this.telemetry = new CaptionTelemetry((channel) => this.#ownChannels.has(channel));
  }

  get #meetingConnection(): RTCPeerConnection | undefined {
    return this.#meeting.kind === "live" ? this.#meeting.connection : undefined;
  }

  isOwn(channel: RTCDataChannel): boolean {
    return this.#ownChannels.has(channel);
  }

  hasMeetingConnection(): boolean {
    return this.#meetingConnection !== undefined;
  }

  postHookState(): void {
    // RTCPeerConnection.close() fires no connectionstatechange, so the close is read here. The
    // state change posts.
    const connection = this.#meetingConnection;
    if (connection?.connectionState === "closed") {
      this.onConnectionState(connection);
      return;
    }
    const meetingConnection: MeetingConnection = this.#meeting.kind;
    this.#post({
      t: "hook_state",
      installed: true,
      caption_channels_opened_at: this.#captionChannelsOpenedAtMs ?? null,
      meeting_connection: meetingConnection,
    });
  }

  /**
   * Reads the meeting connection's state. Meet's own `close()` fires no event, so the hook's
   * timer asks once a second, and the content script hears of a call Meet left within that.
   */
  noteMeetingConnectionState(): void {
    const connection = this.#meetingConnection;
    if (connection) this.onConnectionState(connection);
  }

  onChannel(connection: RTCPeerConnection, channel: RTCDataChannel): void {
    this.#noteSeen(channel);
    this.#watch(channel);
    if (channel.label === "captions_v2") {
      this.#withMeetChannel.add(connection);
      this.#openOwnCaptionChannels(connection);
    }
    if (channel.label === "collections") this.#adopt(connection);
  }

  onConnectionState(connection: RTCPeerConnection): void {
    const state = connection.connectionState;
    if ((state === "closed" || state === "failed") && this.#meetingConnection === connection) {
      this.#meeting = { kind: state };
      // A rejoin in this tab must wait for the new connection's channels.
      this.#captionChannelsOpenedAtMs = undefined;
      this.postHookState();
    }
  }

  /** Closes the hook's open caption channels; each close listener opens a new one later. */
  reopenOwnCaptionChannels(): void {
    const open = this.telemetry.ownOpenChannels();
    if (!this.#meetingConnection || open.length === 0) return;
    this.#captionChannelsOpenedAtMs = undefined;
    this.postHookState();
    for (const channel of open) this.#native.close.call(channel);
  }

  /** Channel states, frame counters and Meet's build. No frame content. */
  snapshot(): Record<string, unknown> {
    return {
      channels: this.#seenChannels.map((entry) => ({
        label: entry.label,
        ready_state: entry.channel?.readyState ?? "closed",
        is_own: entry.isOwn,
      })),
      has_meeting_connection: this.#meetingConnection !== undefined,
      meeting_connection_state: this.#meetingConnection?.connectionState ?? null,
      caption_channels_opened_at: this.#captionChannelsOpenedAtMs ?? null,
      frame_counters: this.#reader.counters(),
    };
  }

  #noteSeen(channel: RTCDataChannel): void {
    const entry: SeenChannel = { label: channel.label, isOwn: this.isOwn(channel), channel };
    channel.addEventListener("close", () => {
      entry.channel = undefined;
    });
    this.#seenChannels.push(entry);
    if (this.#seenChannels.length > SNAPSHOT_CHANNELS) this.#seenChannels.shift();
  }

  #watch(channel: RTCDataChannel): void {
    const label = readLabel.safeParse(channel.label);
    if (this.#watchedChannels.has(channel) || !label.success) return;
    this.#watchedChannels.add(channel);
    const stats = CAPTION_LABELS.includes(label.data) ? this.telemetry.track(channel) : undefined;
    // Gzip inflation is async. The chain keeps one channel's frames in arrival order.
    let chain = Promise.resolve();
    channel.addEventListener("message", (event) => {
      const data: unknown = event.data;
      chain = chain
        .then(() => this.#onFrame(channel, label.data, stats, data))
        .catch(() => undefined);
    });
  }

  async #onFrame(
    channel: RTCDataChannel,
    label: ReadLabel,
    stats: ChannelStats | undefined,
    data: unknown,
  ): Promise<void> {
    const bytes = await frameBytes(data);
    if (stats) this.telemetry.noteRawFrame(stats, bytes);
    // A text frame on a caption channel is not Meet's caption protocol.
    if (!bytes) {
      if (stats) this.telemetry.noteOutcome(stats, "rejected", 0);
      return;
    }
    const reading = await this.#reader.frame(label, bytes);
    if (stats) this.telemetry.noteOutcome(stats, reading.outcome, reading.captions);
    if (!this.isOwn(channel)) return;
    for (const ack of reading.acks) {
      if (channel.readyState !== "open") continue;
      channel.send(new Uint8Array(ack));
      if (stats) stats.acks += 1;
    }
  }

  #openCaptionChannel(connection: RTCPeerConnection, label: string, attempt: number): void {
    let channel: RTCDataChannel;
    try {
      // The native call, so the createDataChannel wrapper never reads this channel as Meet's.
      channel = this.#native.createDataChannel.call(connection, label, {
        ordered: true,
        maxRetransmits: 10,
      });
    } catch (error) {
      const text = error instanceof Error ? error.message : String(error);
      this.#post({ t: "caption_channel_failed", label, error: text });
      return;
    }
    channel.binaryType = "arraybuffer";
    this.#ownChannels.add(channel);
    this.#noteSeen(channel);
    this.#watch(channel);
    // A press while the hook's captions_v2 is not open would turn Meet's caption box on, so the
    // opened time holds exactly while it is open.
    if (label === "captions_v2") this.#noteOpenTime(connection, channel);
    channel.addEventListener("close", () => {
      if (label === "captions_v2" && this.#meetingConnection === connection) {
        this.#captionChannelsOpenedAtMs = undefined;
        this.postHookState();
      }
      const state = connection.connectionState;
      const isLive = state !== "closed" && state !== "failed";
      if (isLive && this.#meetingConnection === connection && attempt < REOPEN_ATTEMPTS) {
        setTimeout(() => {
          this.#openCaptionChannel(connection, label, attempt + 1);
        }, REOPEN_DELAY_MS);
      }
    });
  }

  #noteOpenTime(connection: RTCPeerConnection, channel: RTCDataChannel): void {
    const noteOpen = () => {
      if (this.#meetingConnection !== connection) return;
      this.#captionChannelsOpenedAtMs = Date.now();
      this.postHookState();
    };
    if (channel.readyState === "open") noteOpen();
    else channel.addEventListener("open", noteOpen, { once: true });
  }

  #openOwnCaptionChannels(connection: RTCPeerConnection): void {
    if (this.#meetingConnection !== connection || this.#withOwnChannels.has(connection)) return;
    if (connection.signalingState === "closed") return;
    this.#withOwnChannels.add(connection);
    this.telemetry.noteEvent("meet.caption.channels.opened", {
      "meet.caption.channels.wait_ms": Date.now() - this.#adoptedAtMs,
      "meet.caption.channels.is_meet_channel_seen": this.#withMeetChannel.has(connection),
    });
    for (const label of CAPTION_LABELS) this.#openCaptionChannel(connection, label, 0);
  }

  #adopt(connection: RTCPeerConnection): void {
    if (this.#meetingConnection === connection) return;
    this.#meeting = { kind: "live", connection };
    this.#adoptedAtMs = Date.now();
    this.#captionChannelsOpenedAtMs = undefined;
    this.postHookState();
    this.#reader.newCall();
    if (this.#withMeetChannel.has(connection)) {
      this.#openOwnCaptionChannels(connection);
      return;
    }
    setTimeout(() => {
      this.#openOwnCaptionChannels(connection);
    }, MEET_CAPTION_CHANNEL_WAIT_MS);
  }
}
