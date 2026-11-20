// Sends each tab's telemetry post to the app. Counters and frames are never stored: a lost
// second costs nothing. Raw frames go only for a session that captures. Events happen once, such
// as a channel opening, so the worker holds them in memory until the app is welcomed.
import type { TelemetryEvent } from "../shared/page-messages";
import type { TabTelemetry } from "../shared/tab-messages";
import { DEBUG_MODE_KEY } from "../shared/worker-state";
import { framesMessage, isDebugModeOn, telemetryMessage } from "./telemetry-rows";
import { tellPort, type WorkerContext } from "./worker-context";
import { z } from "zod";
import { isCapturing } from "./session-book";
import { readBook, readSessionValue } from "./worker-storage";

const MAX_HELD_TELEMETRY_EVENTS = 200;

const heldEvents = new Map<string, TelemetryEvent[]>();

async function readDebugModeUntil(): Promise<string | undefined> {
  return readSessionValue(DEBUG_MODE_KEY, z.string());
}

export async function relayTelemetry(context: WorkerContext, post: TabTelemetry): Promise<void> {
  const events = [...(heldEvents.get(post.session_id) ?? []), ...post.events];
  if (!context.native.isWelcomed) {
    if (events.length > 0)
      heldEvents.set(post.session_id, events.slice(0, MAX_HELD_TELEMETRY_EVENTS));
    return;
  }
  heldEvents.delete(post.session_id);
  const telemetry = telemetryMessage(post, events);
  if (telemetry) context.native.send(telemetry);
  // Raw frames can hold content, which a stopped or declined session must not send.
  const frames = framesMessage(post);
  if (!frames || !isDebugModeOn(await readDebugModeUntil(), Date.now())) return;
  if (isCapturing(await readBook(), post.session_id)) context.native.send(frames);
}

/** The tab's page hook copies raw caption frames only while debug mode runs. */
export async function tellDebugMode(port: chrome.runtime.Port): Promise<void> {
  const until = await readDebugModeUntil();
  const untilMs = until !== undefined && isDebugModeOn(until, Date.now()) ? Date.parse(until) : 0;
  tellPort(port, { type: "debug_mode", until_ms: untilMs });
}
