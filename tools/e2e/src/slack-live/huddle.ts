// The pass's one test huddle: start it in Slack, find the reader's `started` line, and leave it.

import * as ax from "./ax";
import { BLACKHOLE, type LocalConfig } from "./config";
import { openChannel } from "./mac";
import type { Restorer } from "./restore";
import type { OutboxLine } from "./outbox";
import type { DevStores } from "./dev-stores";
import {
  CHANNEL_SHOWN_MS,
  HUDDLE_END_SEEN_MS,
  HUDDLE_SEEN_MS,
  JOINED_MS,
  MIC_LISTED_MS,
  PREVIEW_MS,
  READER_IDLE_MS,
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
  // A huddle left moments ago reads to the reader as a closed window for about 20 s, and a new
  // huddle then joins that one with no `started` line of its own.
  await waitFor("the reader to end the last huddle", READER_IDLE_MS, () =>
    Promise.resolve(stores.outbox.isReaderInHuddle() ? undefined : true),
  );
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

/**
 * Slack hears BlackHole only when it is Slack's huddle microphone. A microphone the owner picked in
 * Slack ("(Preferred)" in its Audio settings menu) overrides the system input, and Slack then
 * captions a silent room. So the pass picks BlackHole in Slack, once the reader has pressed the
 * Captions tab: that press closes an open menu. The pick lasts for this huddle
 * only: the owner's "(Preferred)" microphone stays as it was (seen in Slack 4.52.182).
 */
export async function useBlackHoleInSlack(evidence: string[]): Promise<void> {
  await waitFor(`BlackHole picked in Slack's audio menu`, MIC_LISTED_MS, async () =>
    (await ax.pickSlackMic(BLACKHOLE)) ? true : undefined,
  );
  evidence.push(`picked "${BLACKHOLE}" as Slack's microphone for this huddle`);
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
