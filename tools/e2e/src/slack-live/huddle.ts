// One test huddle: start it in Slack, find the reader's `started` line, and leave it. The pass
// runs three, so the start and the leave are one call each.

import * as ax from "./ax";
import type { LocalConfig } from "./config";
import { openChannel } from "./mac";
import type { Restorer } from "./restore";
import { newestRowId, startedHuddle, type OutboxLine } from "./outbox";
import { callOf } from "./server";
import { HUDDLE_END_SEEN_MS, HUDDLE_SEEN_MS, UPLOAD_MS } from "./timers";
import { waitFor } from "./wait";

/** Slack draws the channel header after the deep link; the window may need to come up first. */
const CHANNEL_SHOWN_MS = 10_000;
/** Slack joins the huddle after its media setup. */
const JOINED_MS = 10_000;
/** Slack 4.52 opens the preview window 2 to 3 s after the header press; the wait ends as soon
 * as its Start button shows. */
const PREVIEW_MS = 8_000;

export interface StartedHuddle {
  readonly huddleId: string;
  readonly started: OutboxLine;
  readonly callId: string;
  /** From the press of Start to the reader's `started` line in the outbox. */
  readonly seenMs: number;
}

export async function startHuddle(
  config: LocalConfig,
  restorer: Restorer,
  evidence: string[],
): Promise<StartedHuddle> {
  const afterRowId = newestRowId();
  await openChannel(config);
  await ax.waitHuddleButton(config.slackChannelName, CHANNEL_SHOWN_MS);
  restorer.push("out of the test huddle", leaveIfInHuddle);
  const pressedAt = Date.now();
  const press = await ax.startHuddle(config.slackChannelName, 2_000);
  evidence.push(
    `pressed "Start huddle in ${config.slackChannelName}" in ${String(press.elapsedMs)} ms`,
  );
  const preview = await ax.pressPreviewStart(PREVIEW_MS);
  if (preview.isFound) evidence.push("pressed the preview's Start Huddle");
  const joined = await ax.waitInHuddle(JOINED_MS);
  if (!joined.isFound)
    throw new Error(`Slack showed no "Leave Huddle" button within ${String(JOINED_MS)} ms`);
  evidence.push(`in the huddle ${String(Date.now() - pressedAt)} ms after the press`);
  const started = await waitFor(
    "the reader's started line in the outbox",
    HUDDLE_SEEN_MS + JOINED_MS,
    () => Promise.resolve(startedHuddle(afterRowId)),
  );
  const seenMs = Date.now() - pressedAt;
  evidence.push(
    `outbox row ${String(started.id)}: started, huddle ${started.stream_key}, ${String(seenMs)} ms after the press`,
  );
  const call = await waitFor("the server's call for the huddle", UPLOAD_MS, () =>
    callOf(started.stream_key),
  );
  evidence.push(`server call ${call.id} state ${call.state}`);
  return { huddleId: started.stream_key, started, callId: call.id, seenMs };
}

/** Leaves the huddle in Slack and waits for Slack to show it left. */
export async function leaveHuddle(evidence: string[]): Promise<void> {
  const left = await ax.leaveHuddle(HUDDLE_END_SEEN_MS);
  evidence.push(`pressed "Leave huddle" in ${String(left.elapsedMs)} ms`);
}

/** Leaves a huddle the pass may still be in, as a failed step can leave one open. */
async function leaveIfInHuddle(): Promise<void> {
  if (await ax.isInHuddle()) await ax.leaveHuddle(HUDDLE_END_SEEN_MS);
}
