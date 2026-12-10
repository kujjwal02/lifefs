// Decoders for Meet's data channel frames and RPC responses. Field numbers and their sources are
// in PROTOCOL-NOTES.md. No DOM, no network.
import {
  descend,
  type Fields,
  messageField,
  parseFields,
  repeatedMessages,
  stringField,
  varintField,
} from "./wire-format";

/** What one frame held: a value, a control frame with nothing to read, or a failure. */
export type Decoded<T> =
  | { readonly kind: "parsed"; readonly value: T }
  | { readonly kind: "control" }
  | { readonly kind: "rejected"; readonly reason: string };

const rejected = (reason: string) => ({ kind: "rejected", reason }) as const;
const parsed = <T>(value: T): Decoded<T> => ({ kind: "parsed", value });

export interface DecodedCaption {
  readonly deviceId: string;
  readonly utteranceId: bigint;
  readonly version: bigint;
  readonly text: string;
}

export interface DecodedParticipant {
  readonly deviceId: string;
  readonly name: string;
  readonly status: number | undefined;
  readonly isSelf: boolean;
  readonly parentDeviceId: string | undefined;
}

export interface DecodedChat {
  readonly messageId: string;
  readonly deviceId: string;
  readonly sentMs: number | undefined;
  readonly text: string;
}

export interface DecodedCollections {
  readonly participants: readonly DecodedParticipant[];
  readonly chats: readonly DecodedChat[];
}

function decodeUtteranceV2(utterance: Fields): Decoded<DecodedCaption> {
  try {
    const caption = messageField(utterance, 3);
    const deviceId = caption ? stringField(caption, 6) : undefined;
    if (!caption || !deviceId) return rejected("no-device");
    const utteranceId = varintField(utterance, 1);
    if (!utteranceId) return rejected("no-utterance-id");
    return parsed({
      deviceId,
      utteranceId,
      version: varintField(utterance, 2) ?? 0n,
      text: stringField(caption, 3) ?? "",
    });
  } catch {
    return rejected("decode-threw");
  }
}

function utterancesV2(bytes: Uint8Array): Decoded<Fields[]> {
  try {
    const first = messageField(parseFields(bytes), 1);
    if (!first) return rejected("no-utterance");
    if (first.has(3)) return parsed([first]);
    // Meet also wraps utterances one level deeper, next to status entries with no caption. A
    // wrapper with fields but no utterance is the control frame Meet sends each second.
    const utterances = repeatedMessages(first, 1).filter((entry) => entry.has(3));
    if (utterances.length === 0 && first.size > 0) return { kind: "control" };
    return utterances.length === 0 ? rejected("no-utterance") : parsed(utterances);
  } catch {
    return rejected("decode-threw");
  }
}

/** captions_v2: CaptionsV2Packet { 1: utterance { 1: id, 2: version, 3: caption } }. */
export function decodeCaptionV2(bytes: Uint8Array): Decoded<DecodedCaption[]> {
  const found = utterancesV2(bytes);
  if (found.kind !== "parsed") return found;
  // One bad utterance must not drop the good ones next to it.
  const decoded = found.value.map(decodeUtteranceV2);
  const captions = decoded.flatMap((caption) => (caption.kind === "parsed" ? [caption.value] : []));
  if (captions.length > 0) return parsed(captions);
  const firstFailure = decoded.at(0);
  return firstFailure?.kind === "rejected" ? firstFailure : rejected("no-utterance");
}

/** captions (legacy): { 1: caption { 1: device, 2: id, 3: version, 6: text }, 2: control }. */
export function decodeCaptionV1(bytes: Uint8Array): Decoded<DecodedCaption> {
  try {
    const fields = parseFields(bytes);
    if (fields.has(2)) return { kind: "control" };
    const caption = messageField(fields, 1);
    if (!caption) return rejected("no-caption");
    const deviceId = stringField(caption, 1);
    if (!deviceId) return rejected("no-device");
    const utteranceId = varintField(caption, 2);
    if (!utteranceId) return rejected("no-utterance-id");
    return parsed({
      deviceId,
      utteranceId,
      version: varintField(caption, 3) ?? 0n,
      text: stringField(caption, 6) ?? "",
    });
  } catch {
    return rejected("decode-threw");
  }
}

/** The first value that is a non-empty string, or "". */
function firstNonEmpty(...values: readonly (string | undefined)[]): string {
  return values.find((value) => value !== undefined && value !== "") ?? "";
}

// { 1: device id, 2: full name, 4: status, 7: local user only, 21: parent device, 29: name }
function decodeParticipant(fields: Fields): DecodedParticipant[] {
  const deviceId = stringField(fields, 1);
  if (!deviceId) return [];
  const status = varintField(fields, 4);
  return [
    {
      deviceId,
      name: firstNonEmpty(stringField(fields, 2), stringField(fields, 29)),
      status: status === undefined ? undefined : Number(status),
      isSelf: fields.has(7),
      parentDeviceId: stringField(fields, 21),
    },
  ];
}

function timestampMs(timestamp: Fields | undefined): number | undefined {
  const seconds = timestamp ? varintField(timestamp, 1) : undefined;
  if (timestamp === undefined || seconds === undefined) return undefined;
  const nanos = varintField(timestamp, 2) ?? 0n;
  return Number(seconds * 1000n + nanos / 1000000n);
}

// { 1: message name, 2: device id, 4: sent time { 1: s, 2: ns }, 5: { 1: text } }
function decodeChatMessage(fields: Fields): DecodedChat[] {
  const deviceId = stringField(fields, 2);
  const body = messageField(fields, 5);
  const text = body ? stringField(body, 1) : undefined;
  if (!deviceId || !text) return [];
  const sentMs = timestampMs(messageField(fields, 4));
  const fallbackId = `${deviceId}/${sentMs === undefined ? "" : String(sentMs)}`;
  const messageId = firstNonEmpty(stringField(fields, 1), fallbackId);
  return [{ messageId, deviceId, sentMs, text }];
}

/** collections: { 1: { 2: { 13: { 1: { 2: participant[] }, 4: { 2: chat }[] } } } } */
export function decodeCollections(bytes: Uint8Array): Decoded<DecodedCollections> {
  try {
    const fields = parseFields(bytes);
    if (!fields.has(1)) return rejected("no-body");
    const inner = descend(fields, [1, 2, 13]);
    if (!inner) return parsed({ participants: [], chats: [] });
    const list = messageField(inner, 1);
    const participants = list ? repeatedMessages(list, 2).flatMap(decodeParticipant) : [];
    const chats = repeatedMessages(inner, 4)
      .flatMap((wrapper) => {
        const message = messageField(wrapper, 2);
        return message ? [message] : [];
      })
      .flatMap(decodeChatMessage);
    return parsed({ participants, chats });
  } catch {
    return rejected("decode-threw");
  }
}

// Meet sends CreateMeetingMessage over meet_messages, not HTTP: { 1: { 1: { 1: call id, 3: {
// 1: { 2: chat } } } } } out, and the reply { 1: { 1: { 1: call id, 4: { 1: chat } } } } in.
// The reply is the only copy of the user's own chat line this page receives.
const CREATE_MESSAGE_REPLY_PATH = [1, 1, 4, 1];

function decodeCreateMessageReply(bytes: Uint8Array): DecodedChat[] {
  // A bare chat's field 1 is a string, so reading it as a message level throws.
  try {
    const chat = descend(parseFields(bytes), CREATE_MESSAGE_REPLY_PATH);
    return chat ? decodeChatMessage(chat) : [];
  } catch {
    return [];
  }
}

/** meet_messages: a CreateMeetingMessage reply, the collections chat nesting, or a bare chat. */
export function decodeMeetMessage(bytes: Uint8Array): Decoded<readonly DecodedChat[]> {
  const reply = decodeCreateMessageReply(bytes);
  if (reply.length > 0) return parsed(reply);
  const nested = decodeCollections(bytes);
  if (nested.kind === "parsed" && nested.value.chats.length > 0) return parsed(nested.value.chats);
  try {
    const chats = decodeChatMessage(parseFields(bytes));
    return chats.length > 0 ? parsed(chats) : rejected("no-chat");
  } catch {
    return rejected("decode-threw");
  }
}

/** SyncMeetingSpaceCollections response: { 2: { 2: { 2: participant[] } } } */
export function decodeSyncCollections(bytes: Uint8Array): Decoded<readonly DecodedParticipant[]> {
  try {
    const list = descend(parseFields(bytes), [2, 2]);
    if (!list) return rejected("no-list");
    return parsed(repeatedMessages(list, 2).flatMap(decodeParticipant));
  } catch {
    return rejected("decode-threw");
  }
}

const DEVICE_NAME_PATTERN = /spaces\/[A-Za-z0-9_-]+\/devices\/[A-Za-z0-9_-]+/;

/** The local device name in a request or response body, if it holds one. */
export function findDeviceName(body: string | Uint8Array): string | undefined {
  const text = typeof body === "string" ? body : new TextDecoder().decode(body);
  return DEVICE_NAME_PATTERN.exec(text)?.[0];
}
