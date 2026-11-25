// The pass's one test huddle: start it in Slack, find the reader's `started` line, and leave it.

import * as ax from "./ax";
import type { LocalConfig } from "./config";
import { openChannel } from "./mac";
import type { Restorer } from "./restore";
import type { OutboxLine } from "./outbox";
import type { DevStores } from "./dev-stores";
import {
  CHANNEL_SHOWN_MS,
  HUDDLE_END_SEEN_MS,
  HUDDLE_SEEN_MS,
  JOINED_MS,
  PREVIEW_MS,
  START_PRESS_MS,
  UPLOAD_MS,
} from "./timers";
import { waitFor } from "./wait";

export interface StartedHuddle {
  readonly huddleId: string;
  readonly started: OutboxLine;
  readonly callId: string;
  /** From the press of Start to the reader's `started` line in the outbox. */
  readonly seenMs: number;
}

export async function startHuddle(
  config: LocalConfig,
  stores: DevStores,
  restorer: Restorer,
  evidence: string[],
): Promise<StartedHuddle> {
  const afterRowId = stores.outbox.newestRowId();
  await openChannel(config);
  await ax.waitHuddleButton(config.slackChannelName, CHANNEL_SHOWN_MS);
  restorer.push("out of the test huddle", leaveIfInHuddle);
  const pressedAt = Date.now();
  const press = await ax.startHuddle(config.slackChannelName, START_PRESS_MS);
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
    () => Promise.resolve(stores.outbox.startedHuddle(afterRowId)),
  );
  const seenMs = Date.now() - pressedAt;
  evidence.push(
    `outbox row ${String(started.id)}: started, huddle ${started.stream_key}, ${String(seenMs)} ms after the press`,
  );
  const call = await waitFor("the server's call for the huddle", UPLOAD_MS, () =>
    stores.server.callOf(started.stream_key),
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
