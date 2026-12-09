// Caption channel telemetry in the page: counters per channel, lifecycle events and, in debug
// mode, raw frames. The frame path does integer increments only. Posted once a second.
import {
  MAX_RAW_FRAME_BASE64_CHARS,
  MAX_TELEMETRY_EVENTS,
  MAX_TELEMETRY_FRAMES,
} from "../shared/message-bounds";
import type {
  ChannelCounts,
  RawFrame,
  TelemetryAttributes,
  TelemetryEvent,
} from "../shared/page-messages";
import type { FrameOutcome } from "./frame-accounting";
import { bytesToBase64 } from "./wire-format";

// The message bounds cap what one post carries, so a burst cannot grow the page's memory, and
// a debug frame copy stays small enough that the post still parses.
const MAX_RAW_FRAME_BYTES = (MAX_RAW_FRAME_BASE64_CHARS / 4) * 3;
// RTCErrorEvent.error.errorDetail values in the WebRTC spec. Anything else reads "unknown".
const CHANNEL_ERROR_DETAILS = new Set([
  "data-channel-failure",
  "dtls-failure",
  "fingerprint-failure",
  "sctp-failure",
  "sdp-syntax-error",
  "hardware-encoder-not-available",
  "hardware-encoder-error",
]);

interface ChannelStats {
  readonly channel: RTCDataChannel;
  /** Numbers tracked channels from 1: a rejoin's channel can reuse a label and id. */
  readonly serial: number;
  readonly startedAtMs: number;
  raw: number;
  parsed: number;
  control: number;
  rejected: number;
  acks: number;
  isFirstFrameSeen: boolean;
  isFirstCaptionSeen: boolean;
  isClosed: boolean;
}

export interface TelemetryPost {
  readonly channels: ChannelCounts[];
  readonly events: TelemetryEvent[];
  readonly frames: RawFrame[];
}

export class CaptionTelemetry {
  readonly #stats = new Map<RTCDataChannel, ChannelStats>();
  readonly #isOwn: (channel: RTCDataChannel) => boolean;
  #lastSerial = 0;
  #events: TelemetryEvent[] = [];
  #frames: RawFrame[] = [];
  /** Raw frames are copied only while the app's debug mode runs: base64 costs page time. */
  debugModeUntilMs = 0;

  constructor(isOwn: (channel: RTCDataChannel) => boolean) {
    this.#isOwn = isOwn;
  }

  get hasNothing(): boolean {
    return this.#stats.size === 0 && this.#events.length === 0;
  }

  noteEvent(name: string, attributes: TelemetryAttributes): void {
    if (this.#events.length >= MAX_TELEMETRY_EVENTS) return;
    this.#events.push({ at_ms: Date.now(), name, attributes });
  }

  channelAttributes(channel: RTCDataChannel): TelemetryAttributes {
    const stats = this.#stats.get(channel);
    return {
      "meet.caption.channel.label": channel.label,
      "meet.caption.channel.is_own": this.#isOwn(channel),
      "meet.caption.channel.negotiated": channel.negotiated,
      ...(channel.id === null ? {} : { "meet.caption.channel.id": channel.id }),
      ...(stats ? { "meet.caption.channel.serial": stats.serial } : {}),
    };
  }

  channelOptionAttributes(channel: RTCDataChannel): TelemetryAttributes {
    return {
      ...this.channelAttributes(channel),
      "meet.caption.channel.ordered": channel.ordered,
      ...(channel.maxRetransmits === null
        ? {}
        : { "meet.caption.channel.max_retransmits": channel.maxRetransmits }),
    };
  }

  /** Starts counting a caption channel. Returns its stats for the frame path. */
  track(channel: RTCDataChannel): ChannelStats {
    this.#lastSerial += 1;
    const stats: ChannelStats = {
      channel,
      serial: this.#lastSerial,
      startedAtMs: Date.now(),
      raw: 0,
      parsed: 0,
      control: 0,
      rejected: 0,
      acks: 0,
      isFirstFrameSeen: false,
      isFirstCaptionSeen: false,
      isClosed: false,
    };
    this.#stats.set(channel, stats);
    const noteOpened = () => {
      this.noteEvent("meet.caption.channel.opened", this.channelOptionAttributes(channel));
    };
    if (channel.readyState === "open") noteOpened();
    else channel.addEventListener("open", noteOpened, { once: true });
    channel.addEventListener("close", () => {
      this.#noteClosed(stats);
    });
    channel.addEventListener("error", (event) => {
      const detail = event instanceof RTCErrorEvent ? event.error.errorDetail : "unknown";
      this.noteEvent("meet.caption.channel.error", {
        ...this.channelAttributes(channel),
        "error.type": CHANNEL_ERROR_DETAILS.has(detail) ? detail : "unknown",
      });
    });
    return stats;
  }

  noteRawFrame(stats: ChannelStats, bytes: Uint8Array | undefined): void {
    stats.raw += 1;
    if (!stats.isFirstFrameSeen) {
      stats.isFirstFrameSeen = true;
      this.noteEvent("meet.caption.first_frame", this.#ageAttributes(stats));
    }
    if (bytes === undefined || bytes.length > MAX_RAW_FRAME_BYTES) return;
    const isCopying = Date.now() < this.debugModeUntilMs;
    if (!isCopying || this.#frames.length >= MAX_TELEMETRY_FRAMES) return;
    this.#frames.push({
      channel: stats.channel.label,
      channel_id: stats.channel.id,
      is_own: this.#isOwn(stats.channel),
      at_ms: Date.now(),
      byte_length: bytes.length,
      bytes_base64: bytesToBase64(bytes),
    });
  }

  noteOutcome(stats: ChannelStats, outcome: FrameOutcome, captions: number): void {
    stats[outcome] += 1;
    if (captions > 0 && !stats.isFirstCaptionSeen) {
      stats.isFirstCaptionSeen = true;
      this.noteEvent("meet.caption.first_caption", this.#ageAttributes(stats));
    }
  }

  /** Open caption channels this hook opened itself. */
  ownOpenChannels(): RTCDataChannel[] {
    return [...this.#stats.keys()].filter(
      (channel) => this.#isOwn(channel) && channel.readyState === "open",
    );
  }

  /** The counts and events since the last post. A closed channel goes after its final post. */
  takePost(): TelemetryPost {
    const channels: ChannelCounts[] = [];
    for (const stats of this.#stats.values()) {
      const channel = stats.channel;
      // RTCPeerConnection.close() closes its channels and fires no close event on them.
      if (channel.readyState === "closed") this.#noteClosed(stats);
      // A channel has an id once its transport is up, and no frame comes before that.
      if (channel.id !== null) channels.push(this.#counts(stats, channel.id));
      if (stats.isClosed) this.#stats.delete(channel);
    }
    const post = { channels, events: this.#events, frames: this.#frames };
    this.#events = [];
    this.#frames = [];
    return post;
  }

  #counts(stats: ChannelStats, id: number): ChannelCounts {
    return {
      label: stats.channel.label,
      id,
      serial: stats.serial,
      is_own: this.#isOwn(stats.channel),
      started_at_ms: stats.startedAtMs,
      raw: stats.raw,
      parsed: stats.parsed,
      control: stats.control,
      rejected: stats.rejected,
      acks: stats.acks,
    };
  }

  #ageAttributes(stats: ChannelStats): TelemetryAttributes {
    return {
      ...this.channelAttributes(stats.channel),
      "meet.caption.channel.age_ms": Date.now() - stats.startedAtMs,
    };
  }

  #noteClosed(stats: ChannelStats): void {
    if (stats.isClosed) return;
    stats.isClosed = true;
    this.noteEvent("meet.caption.channel.closed", {
      ...this.channelAttributes(stats.channel),
      "meet.caption.channel.lifetime_ms": Date.now() - stats.startedAtMs,
    });
  }
}

export type { ChannelStats };
