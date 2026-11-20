// Call events in their wire shapes. Every event the extension sends is built here, so the schema
// has one owner, the Rust types in crates/sources/meet. Times go in as milliseconds and out as RFC 3339 UTC strings.

import type { CallEvent as WireCallEvent } from "../gen/CallEvent";
import type { EndReason } from "../gen/EndReason";
import type { HealthSource } from "../gen/HealthSource";
import type { ReadSource } from "../gen/ReadSource";
import type { RosterParticipant } from "../gen/RosterParticipant";

export type { RosterParticipant };

/** Which reader produced a caption or chat line. */
export type LineSource = ReadSource;
/** The caption source the policy picked. "none" until a reader delivers. */
export type CaptionSource = HealthSource;

/**
 * Why a call ended, from the ones this extension sends. The content script sends left, kicked
 * and page_unload (the call controls vanished with no Leave press); the worker sends tab_closed,
 * page_unload and stopped (a stopped call resumed after the
 * resume window). idle and app_restarted are meeting-capture's; lifefs never sends them.
 */
export type CallEndReason = Exclude<EndReason, "idle" | "app_restarted">;

type EventOfKind<Kind extends WireCallEvent["kind"]> = Extract<WireCallEvent, { kind: Kind }>;

export type CallStarted = EventOfKind<"call_started"> & {
  readonly title: string;
  /** The worker fills it in: a content script cannot read its tab id. */
  readonly tab_id: number | null;
};
export type Titled = EventOfKind<"titled">;
export type CallEnded = EventOfKind<"call_ended"> & { readonly reason: CallEndReason };
export type CaptionLine = EventOfKind<"caption">;
export type ChatLine = EventOfKind<"chat">;
export type Roster = EventOfKind<"roster">;
export type Health = EventOfKind<"health">;
export type Heartbeat = EventOfKind<"heartbeat">;
export type RecordingStopped = EventOfKind<"recording_stopped">;
export type RecordingResumed = EventOfKind<"recording_resumed">;

export type CallEvent =
  | CallStarted
  | Titled
  | CallEnded
  | CaptionLine
  | ChatLine
  | Roster
  | Health
  | Heartbeat
  | RecordingStopped
  | RecordingResumed;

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

/** The call's title, sent when capture records after a pause: the host stores a paused call's
 * start without it (decision 54). */
export function titled(atMs: number, title: string): Titled {
  return { kind: "titled", at: iso(atMs), title };
}

export function callEnded(atMs: number, reason: CallEndReason): CallEnded {
  return { kind: "call_ended", at: iso(atMs), reason };
}

/** The tab is in the call and recording. Sent each minute, so the server can tell a silent
 * meeting from a call the browser left. */
export function heartbeat(atMs: number): Heartbeat {
  return { kind: "heartbeat", at: iso(atMs) };
}

export function recordingStopped(atMs: number): RecordingStopped {
  return { kind: "recording_stopped", at: iso(atMs) };
}

export function recordingResumed(atMs: number): RecordingResumed {
  return { kind: "recording_resumed", at: iso(atMs) };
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

/** A participant as the page reader reads it. */
interface ParticipantReading {
  readonly deviceId: string;
  readonly name: string;
  readonly isSelf: boolean;
}

export function rosterParticipants(readings: readonly ParticipantReading[]): RosterParticipant[] {
  return readings.map((p) => ({ device_id: p.deviceId, name: p.name, is_self: p.isSelf }));
}

export function roster(atMs: number, participants: readonly RosterParticipant[]): Roster {
  return { kind: "roster", at: iso(atMs), participants: [...participants] };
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
