// Builds the native telemetry messages from a tab's once-a-second telemetry post. Pure.
//
// A channel's counts are cumulative from its start. The app builds the metric row from them, so
// the message carries counts and codes only, never a point key.
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import type { ChannelCounts, TelemetryEvent } from "../shared/page-messages";
import type { TabTelemetry } from "../shared/tab-messages";

const TELEMETRY_SCHEMA = 2;

const iso = (atMs: number) => new Date(atMs).toISOString();

function channelCounts(channel: ChannelCounts) {
  return {
    label: channel.label,
    id: channel.id,
    serial: channel.serial,
    is_own: channel.is_own,
    started_at: iso(channel.started_at_ms),
    raw: channel.raw,
    parsed: channel.parsed,
    control: channel.control,
    rejected: channel.rejected,
    acks: channel.acks,
  };
}

/** The `telemetry` message for one tab post, or undefined when it holds nothing. `events` may
 * include events held from earlier posts. */
export function telemetryMessage(post: TabTelemetry, events: readonly TelemetryEvent[]) {
  if (post.channels.length === 0 && events.length === 0) return undefined;
  return {
    type: "telemetry",
    schema: TELEMETRY_SCHEMA,
    session_id: post.session_id,
    at: iso(post.at_ms),
    channels: post.channels.map(channelCounts),
    events: events.map((event) => ({
      at: iso(event.at_ms),
      name: event.name,
      attributes: event.attributes,
    })),
  } as const satisfies ExtensionMessage;
}

/** The `telemetry_frames` message for one tab post, or undefined when it holds no frame. */
export function framesMessage(post: TabTelemetry) {
  if (post.frames.length === 0) return undefined;
  return {
    type: "telemetry_frames",
    session_id: post.session_id,
    frames: post.frames.map((frame) => ({
      channel: frame.channel,
      channel_id: frame.channel_id,
      is_own: frame.is_own,
      at: iso(frame.at_ms),
      byte_length: frame.byte_length,
      bytes_base64: frame.bytes_base64,
    })),
  } as const;
}

/** Whether the app's debug mode runs at nowMs. `until` is the RFC 3339 end the app sent. */
export function isDebugModeOn(until: string | undefined, nowMs: number): boolean {
  if (until === undefined) return false;
  const untilMs = Date.parse(until);
  return Number.isFinite(untilMs) && untilMs > nowMs;
}
