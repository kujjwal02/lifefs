// Schema-less protobuf access for Meet's frames. Google publishes no schema, so frames are read by
// field number (see PROTOCOL-NOTES.md). @bufbuild/protobuf's wire reader does the byte work; this
// file adds the field map, the content-free skeleton and the captions_v2 ack.
import { BinaryReader, BinaryWriter, WireType } from "@bufbuild/protobuf/wire";

export type FieldValue =
  | { readonly wire: "varint"; readonly value: bigint }
  | { readonly wire: "len"; readonly bytes: Uint8Array }
  | { readonly wire: "fixed"; readonly bytes: Uint8Array };

/** One message level: field number to every value it holds, in wire order. */
export type Fields = ReadonlyMap<number, readonly FieldValue[]>;

function readValue(reader: BinaryReader, wireType: WireType): FieldValue {
  switch (wireType) {
    case WireType.Varint: {
      const raw = reader.uint64();
      return { wire: "varint", value: typeof raw === "bigint" ? raw : BigInt(raw) };
    }
    case WireType.LengthDelimited:
      return { wire: "len", bytes: reader.bytes() };
    case WireType.Bit64:
    case WireType.Bit32:
      return { wire: "fixed", bytes: reader.skip(wireType) };
    case WireType.StartGroup:
    case WireType.EndGroup:
      throw new Error(`unsupported wire type ${String(wireType)}`);
  }
}

/** Parses one message level. Throws on bytes that are not protobuf. */
export function parseFields(bytes: Uint8Array): Fields {
  const fields = new Map<number, FieldValue[]>();
  const reader = new BinaryReader(bytes);
  while (reader.pos < reader.len) {
    const [fieldNumber, wireType] = reader.tag();
    const value = readValue(reader, wireType);
    const list = fields.get(fieldNumber);
    if (list) list.push(value);
    else fields.set(fieldNumber, [value]);
  }
  return fields;
}

const utf8 = new TextDecoder("utf-8", { fatal: true });

function lenValues(fields: Fields, fieldNumber: number): Uint8Array[] {
  const values = fields.get(fieldNumber) ?? [];
  return values.flatMap((value) => (value.wire === "len" ? [value.bytes] : []));
}

export function stringField(fields: Fields, fieldNumber: number): string | undefined {
  const bytes = lenValues(fields, fieldNumber).at(-1);
  return bytes === undefined ? undefined : utf8.decode(bytes);
}

export function varintField(fields: Fields, fieldNumber: number): bigint | undefined {
  const values = fields.get(fieldNumber) ?? [];
  return values.flatMap((value) => (value.wire === "varint" ? [value.value] : [])).at(-1);
}

export function messageField(fields: Fields, fieldNumber: number): Fields | undefined {
  const bytes = lenValues(fields, fieldNumber).at(-1);
  return bytes === undefined ? undefined : parseFields(bytes);
}

export function repeatedMessages(fields: Fields, fieldNumber: number): Fields[] {
  return lenValues(fields, fieldNumber).map(parseFields);
}

/** Follows single nested messages by field number. Undefined when a level is absent. */
export function descend(fields: Fields, path: readonly number[]): Fields | undefined {
  let current: Fields | undefined = fields;
  for (const fieldNumber of path) {
    if (current === undefined) return undefined;
    current = messageField(current, fieldNumber);
  }
  return current;
}

function isGzipAt(bytes: Uint8Array, offset: number): boolean {
  return bytes[offset] === 0x1f && bytes[offset + 1] === 0x8b && bytes[offset + 2] === 0x08;
}

async function gunzip(bytes: Uint8Array): Promise<Uint8Array> {
  const stream = new Blob([new Uint8Array(bytes)])
    .stream()
    .pipeThrough(new DecompressionStream("gzip"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Meet gzips some frames. Legacy caption frames may carry 3 bytes before the gzip header. */
export async function inflateFrame(bytes: Uint8Array): Promise<Uint8Array> {
  if (isGzipAt(bytes, 0)) return gunzip(bytes);
  if (isGzipAt(bytes, 3)) return gunzip(bytes.subarray(3));
  return bytes;
}

/** CaptionsV2Ack { 1: { 1: { 1: utterance id, 2: version, 3: 1 } } } */
export function encodeCaptionV2Ack(utteranceId: bigint, version: bigint): Uint8Array {
  const ref = new BinaryWriter()
    .tag(1, WireType.Varint)
    .uint64(utteranceId)
    .tag(2, WireType.Varint)
    .uint64(version)
    .tag(3, WireType.Varint)
    .uint64(1n)
    .finish();
  const inner = new BinaryWriter().tag(1, WireType.LengthDelimited).bytes(ref).finish();
  return new BinaryWriter().tag(1, WireType.LengthDelimited).bytes(inner).finish();
}

const SKELETON_DEPTH = 3;
const SKELETON_CHARS = 240;

function wireName(value: FieldValue): string {
  switch (value.wire) {
    case "varint":
      return "VARINT";
    case "fixed":
      return value.bytes.length === 8 ? "I64" : "I32";
    case "len":
      return `LEN(${String(value.bytes.length)})`;
  }
}

function skeletonOf(bytes: Uint8Array, depth: number): string {
  const parts: string[] = [];
  for (const [fieldNumber, values] of parseFields(bytes)) {
    for (const value of values) {
      let children = "";
      if (value.wire === "len" && depth < SKELETON_DEPTH && value.bytes.length > 0) {
        try {
          children = `{${skeletonOf(value.bytes, depth + 1)}}`;
        } catch {
          children = "";
        }
      }
      parts.push(`${String(fieldNumber)}:${wireName(value)}${children}`);
    }
  }
  return parts.join(" ");
}

/** The tag and wire type tree of a frame, with lengths but no content. */
export function skeleton(bytes: Uint8Array): string {
  if (bytes.length === 0) return "(empty)";
  let text: string;
  try {
    text = skeletonOf(bytes, 0);
  } catch {
    text = `not-protobuf(${String(bytes.length)})`;
  }
  return text.length > SKELETON_CHARS ? `${text.slice(0, SKELETON_CHARS - 3)}...` : text;
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let start = 0; start < bytes.length; start += chunk) {
    binary += String.fromCharCode(...bytes.subarray(start, start + chunk));
  }
  return btoa(binary);
}

export function base64ToBytes(text: string): Uint8Array {
  return Uint8Array.from(atob(text.trim()), (char) => char.charCodeAt(0));
}
