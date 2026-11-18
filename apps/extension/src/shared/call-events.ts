// Call events in their wire shapes. Every event the extension sends is built here, so the schema
// has one owner. Times go in as milliseconds and out as RFC 3339 UTC strings.

/** Which reader produced a caption or chat line. */
export type LineSource = "channel" | "dom";
/** The caption source the policy picked. "none" until a reader delivers. */
export type CaptionSource = "none" | LineSource;

/**
 * Why a call ended. The content script sends left and kicked; the worker sends tab_closed,
 * page_unload and stopped (a stopped call resumed after the resume window).
 */
export type CallEndReason = "left" | "kicked" | "tab_closed" | "page_unload" | "stopped";

export interface RosterParticipant {
  readonly device_id: string;
  readonly name: string;
  readonly is_self: boolean;
}

export interface CallStarted {
  readonly kind: "call_started";
  readonly at: string;
  readonly platform: "meet";
  readonly meeting_code: string;
  readonly title: string;
  /** The worker fills it in: a content script cannot read its tab id. */
  readonly tab_id: number | null;
}

export interface CallEnded {
  readonly kind: "call_ended";
  readonly at: string;
  readonly reason: CallEndReason;
}

export interface CaptionLine {
  readonly kind: "caption";
  readonly at: string;
  readonly device_id: string;
  readonly utterance_id: string;
  readonly version: number;
  readonly speaker: string;
  readonly text: string;
  readonly source: LineSource;
}

export interface ChatLine {
  readonly kind: "chat";
  readonly at: string;
  readonly message_id: string;
  /** Absent for a DOM chat line, which has no device. */
  readonly device_id?: string | undefined;
  readonly sender: string;
  readonly text: string;
  readonly source: LineSource;
}

export interface Roster {
  readonly kind: "roster";
  readonly at: string;
  readonly participants: readonly RosterParticipant[];
}

export interface Health {
  readonly kind: "health";
  readonly at: string;
  readonly source: CaptionSource;
  readonly captions_on: boolean;
  readonly caption_box_shown: boolean;
  readonly captions_unavailable: boolean;
  readonly caption_frames_failing: boolean;
  readonly parse_failures: number;
  readonly detail: string | null;
}

export type CallEvent = CallStarted | CallEnded | CaptionLine | ChatLine | Roster | Health;

const iso = (atMs: number): string => new Date(atMs).toISOString();

export function callStarted(atMs: number, meetingCode: string, title: string): CallStarted {
  return {
    kind: "call_started",
    at: iso(atMs),
    platform: "meet",
    meeting_code: meetingCode,
    title,
    tab_id: null,
  };
}

export function callEnded(atMs: number, reason: CallEndReason): CallEnded {
  return { kind: "call_ended", at: iso(atMs), reason };
}

export interface CaptionReading {
  readonly atMs: number;
  readonly deviceId: string;
  readonly utteranceId: string;
  readonly version: number;
  readonly speaker: string;
  readonly text: string;
  readonly source: LineSource;
}

export function captionLine(reading: CaptionReading): CaptionLine {
  return {
    kind: "caption",
    at: iso(reading.atMs),
    device_id: reading.deviceId,
    utterance_id: reading.utteranceId,
    version: reading.version,
    speaker: reading.speaker,
    text: reading.text,
    source: reading.source,
  };
}

export interface ChatReading {
  readonly atMs: number;
  readonly messageId: string;
  readonly deviceId?: string;
  readonly sender: string;
  readonly text: string;
  readonly source: LineSource;
}

export function chatLine(reading: ChatReading): ChatLine {
  const device = reading.deviceId === undefined ? {} : { device_id: reading.deviceId };
  return {
    kind: "chat",
    at: iso(reading.atMs),
    message_id: reading.messageId,
    ...device,
    sender: reading.sender,
    text: reading.text,
    source: reading.source,
  };
}

export function roster(atMs: number, participants: readonly RosterParticipant[]): Roster {
  return { kind: "roster", at: iso(atMs), participants };
}

export interface HealthReading {
  readonly source: CaptionSource;
  readonly captionsOn: boolean;
  readonly captionBoxShown: boolean;
  readonly captionsUnavailable: boolean;
  readonly captionFramesFailing: boolean;
  readonly parseFailures: number;
  readonly detail: string | null;
}

export function health(atMs: number, reading: HealthReading): Health {
  return {
    kind: "health",
    at: iso(atMs),
    source: reading.source,
    captions_on: reading.captionsOn,
    caption_box_shown: reading.captionBoxShown,
    captions_unavailable: reading.captionsUnavailable,
    caption_frames_failing: reading.captionFramesFailing,
    parse_failures: reading.parseFailures,
    detail: reading.detail,
  };
}
