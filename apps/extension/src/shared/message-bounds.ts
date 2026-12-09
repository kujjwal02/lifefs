// Size bounds on what a Meet page can hand the extension. A page script can dispatch any
// CustomEvent, and every message the worker queues goes to the native host and waits there for an
// ack, so an unbounded field could make a message the host cannot take and stall the queue.
import { z } from "zod";

/** A caption, chat line or other free text. Meet splits long speech, so a real line is far shorter. */
export const MAX_TEXT_CHARS = 16 * 1024;
/** A name, id, label or time string. */
export const MAX_NAME_CHARS = 256;
/** People in one roster. Meet caps a call at 1,000. */
export const MAX_ROSTER_ENTRIES = 2000;
/** The largest frame the page reports raw bytes of in a `frame_failed` notice. */
export const MAX_REPORTED_FRAME_BYTES = 256 * 1024;
/** Base64 of `MAX_REPORTED_FRAME_BYTES`. */
export const MAX_REPORTED_FRAME_BASE64_CHARS = Math.ceil(MAX_REPORTED_FRAME_BYTES / 3) * 4;
/** The largest debug frame copy the page posts in its telemetry, as base64. */
export const MAX_RAW_FRAME_BASE64_CHARS = 16 * 1024;
/** Raw frames in one telemetry post. */
export const MAX_TELEMETRY_FRAMES = 1000;
/** Lifecycle events in one telemetry post. */
export const MAX_TELEMETRY_EVENTS = 200;
/** Caption channels in one telemetry post. A call opens a handful. */
export const MAX_TELEMETRY_CHANNELS = 64;
/** Attributes of one telemetry event. */
export const MAX_TELEMETRY_ATTRIBUTES = 32;
/** The largest event message the worker queues for the app, as UTF-8 JSON. */
export const MAX_QUEUED_MESSAGE_BYTES = 1024 * 1024;

export const boundedText = z.string().max(MAX_TEXT_CHARS);
export const boundedName = z.string().max(MAX_NAME_CHARS);
