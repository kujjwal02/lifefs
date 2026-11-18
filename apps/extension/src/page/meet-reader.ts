// Meet frame reader: frames in, readings and notices out. Keeps the device names, the utterance
// versions seen and the per-channel frame counters of the current call. No DOM, no network.
import type { Notice, ReadLabel, Reading } from "../shared/page-messages";
import {
  type DecodedCaption,
  type DecodedChat,
  type DecodedParticipant,
  decodeCaptionV1,
  decodeCaptionV2,
  decodeCollections,
  decodeMeetMessage,
  decodeSyncCollections,
  findDeviceName,
} from "./meet-decoders";
import { FrameAccounting, type FrameCounters, type FrameOutcome } from "./frame-accounting";
import { base64ToBytes, encodeCaptionV2Ack, inflateFrame } from "./wire-format";

// Device status: 1 in the call, 4 refused from the lobby, 6 left, 7 removed.
const ABSENT_STATUSES = new Set([4, 6, 7]);
const REMOVED_STATUS = 7;
const MAX_UTTERANCES = 5000;
const MAX_CHATS = 5000;
const DAY_MS = 86_400_000;

export interface FrameReading {
  readonly outcome: FrameOutcome;
  /** Captions with text in the frame. */
  readonly captions: number;
  /** One per captions_v2 utterance, for the hook to send back on channels it opened. */
  readonly acks: readonly Uint8Array[];
}

interface Device {
  readonly name: string;
  readonly status: number | undefined;
  readonly parentDeviceId: string | undefined;
}

export interface MeetReaderOptions {
  readonly now: () => number;
  readonly emit: (reading: Reading) => void;
  readonly notice: (notice: Notice) => void;
}

// A sent time more than a day from the arrival time is a misread field.
function chatTime(sentMs: number | undefined, arrivedMs: number): number {
  if (sentMs === undefined || Math.abs(sentMs - arrivedMs) >= DAY_MS) return arrivedMs;
  return sentMs;
}

function evictOldest<K, V>(map: Map<K, V>, max: number): void {
  if (map.size <= max) return;
  const oldest = map.keys().next();
  if (oldest.done !== true) map.delete(oldest.value);
}

/** Reads one Meet tab's frames. One instance per page; newCall resets the per-call budget. */
export class MeetReader {
  readonly #devices = new Map<string, Device>();
  readonly #utterances = new Map<string, { version: number; text: string; firstAtMs: number }>();
  readonly #chatIds = new Map<string, true>();
  readonly #options: MeetReaderOptions;
  readonly #frames: FrameAccounting;
  #selfDeviceId: string | undefined;
  #isSelfRemoved = false;
  #lastRosterKey = "";
  #lastRoster: Reading | undefined;
  #isCaptionsV2Seen = false;

  constructor(options: MeetReaderOptions) {
    this.#options = options;
    this.#frames = new FrameAccounting(options);
  }

  /** Decodes one data channel frame. */
  async frame(label: ReadLabel, raw: Uint8Array): Promise<FrameReading> {
    let bytes: Uint8Array;
    try {
      bytes = await inflateFrame(raw);
    } catch {
      this.#frames.note(label, { kind: "rejected", reason: "gunzip-threw" }, raw, raw);
      return { outcome: "rejected", captions: 0, acks: [] };
    }
    return this.#readFrame(label, bytes, raw);
  }

  /** Base64 response of SyncMeetingSpaceCollections. */
  syncCollectionsResponse(base64Text: string): void {
    const decoded = decodeSyncCollections(base64ToBytes(base64Text));
    if (decoded.kind === "parsed") this.#mergeParticipants(decoded.value);
  }

  /** Base64 response of CreateMeetingMessage: the user's own sent chat. */
  createMessageResponse(base64Text: string): void {
    const decoded = decodeMeetMessage(base64ToBytes(base64Text));
    if (decoded.kind === "parsed") this.#emitChats(decoded.value);
  }

  /** A request or response that names the local device. Field 7 in the roster wins. */
  noteSelfDevice(body: string | Uint8Array): void {
    if (this.#selfDeviceId !== undefined) return;
    const deviceId = findDeviceName(body);
    if (deviceId === undefined) return;
    this.#selfDeviceId = deviceId;
    this.#emitRosterIfChanged();
  }

  /** A new meeting connection is a new call, with its own budget of reported failures. */
  newCall(): void {
    this.#frames.newCall();
  }

  lastRoster(): Reading | undefined {
    return this.#lastRoster;
  }

  counters(): Record<ReadLabel, FrameCounters> {
    return this.#frames.counters();
  }

  #nameOf(deviceId: string): string {
    return this.#devices.get(deviceId)?.name ?? "";
  }

  #emitRosterIfChanged(): void {
    const participants = [...this.#devices]
      .filter(([, d]) => !d.parentDeviceId && d.name && !ABSENT_STATUSES.has(d.status ?? 1))
      .map(([deviceId, d]) => ({ deviceId, name: d.name, isSelf: deviceId === this.#selfDeviceId }))
      .sort((a, b) => a.deviceId.localeCompare(b.deviceId));
    if (participants.length === 0) return;
    const key = JSON.stringify(participants);
    if (key === this.#lastRosterKey) return;
    this.#lastRosterKey = key;
    this.#lastRoster = { kind: "roster", atMs: this.#options.now(), participants };
    this.#options.emit(this.#lastRoster);
  }

  #mergeParticipants(participants: readonly DecodedParticipant[]): void {
    for (const p of participants) {
      const known = this.#devices.get(p.deviceId);
      this.#devices.set(p.deviceId, {
        name: p.name || (known?.name ?? ""),
        status: p.status ?? known?.status,
        parentDeviceId: p.parentDeviceId ?? known?.parentDeviceId,
      });
      if (p.isSelf) this.#selfDeviceId = p.deviceId;
      const isRemoved = p.deviceId === this.#selfDeviceId && p.status === REMOVED_STATUS;
      if (isRemoved && !this.#isSelfRemoved) {
        this.#isSelfRemoved = true;
        this.#options.notice({
          kind: "self_removed",
          at: new Date(this.#options.now()).toISOString(),
        });
      }
    }
    this.#emitRosterIfChanged();
  }

  #emitChats(chats: readonly DecodedChat[]): void {
    const arrivedMs = this.#options.now();
    for (const chat of chats) {
      if (this.#chatIds.has(chat.messageId)) continue;
      this.#chatIds.set(chat.messageId, true);
      evictOldest(this.#chatIds, MAX_CHATS);
      this.#options.emit({
        kind: "chat",
        atMs: chatTime(chat.sentMs, arrivedMs),
        messageId: chat.messageId,
        deviceId: chat.deviceId,
        sender: this.#nameOf(chat.deviceId),
        text: chat.text,
        source: "channel",
      });
    }
  }

  #emitCaption(label: ReadLabel, caption: DecodedCaption): void {
    if (label === "captions_v2") this.#isCaptionsV2Seen = true;
    // Legacy and v2 frames number utterances differently. Once v2 works, v1 is a duplicate.
    else if (this.#isCaptionsV2Seen) return;
    if (!caption.text) return;
    const utteranceId =
      label === "captions" ? `v1-${String(caption.utteranceId)}` : String(caption.utteranceId);
    const key = `${caption.deviceId}|${utteranceId}`;
    const version = Number(caption.version);
    const known = this.#utterances.get(key);
    const isStale =
      known !== undefined &&
      (version < known.version || (version === known.version && caption.text === known.text));
    if (isStale) return;
    const firstAtMs = known?.firstAtMs ?? this.#options.now();
    this.#utterances.set(key, { version, text: caption.text, firstAtMs });
    evictOldest(this.#utterances, MAX_UTTERANCES);
    this.#options.emit({
      kind: "caption",
      atMs: firstAtMs,
      deviceId: caption.deviceId,
      utteranceId,
      version,
      speaker: this.#nameOf(caption.deviceId),
      text: caption.text,
      source: "channel",
    });
  }

  #readFrame(label: ReadLabel, bytes: Uint8Array, raw: Uint8Array): FrameReading {
    switch (label) {
      case "captions_v2": {
        const decoded = decodeCaptionV2(bytes);
        const outcome = this.#frames.note(label, decoded, bytes, raw);
        if (decoded.kind !== "parsed") return { outcome, captions: 0, acks: [] };
        for (const caption of decoded.value) this.#emitCaption(label, caption);
        return {
          outcome,
          captions: decoded.value.filter((caption) => caption.text).length,
          acks: decoded.value.map((c) => encodeCaptionV2Ack(c.utteranceId, c.version)),
        };
      }
      case "captions": {
        const decoded = decodeCaptionV1(bytes);
        const outcome = this.#frames.note(label, decoded, bytes, raw);
        if (decoded.kind === "parsed") this.#emitCaption(label, decoded.value);
        const captions = decoded.kind === "parsed" && decoded.value.text ? 1 : 0;
        return { outcome, captions, acks: [] };
      }
      case "collections": {
        const decoded = decodeCollections(bytes);
        const outcome = this.#frames.note(label, decoded, bytes, raw);
        if (decoded.kind === "parsed") {
          this.#mergeParticipants(decoded.value.participants);
          this.#emitChats(decoded.value.chats);
        }
        return { outcome, captions: 0, acks: [] };
      }
      case "meet_messages": {
        const decoded = decodeMeetMessage(bytes);
        const outcome = this.#frames.note(label, decoded, bytes, raw);
        if (decoded.kind === "parsed") this.#emitChats(decoded.value);
        return { outcome, captions: 0, acks: [] };
      }
    }
  }
}
