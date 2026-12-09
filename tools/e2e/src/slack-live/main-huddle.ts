// The pass's huddle: found, captioned, recorded, then stopped from the tray and left.

import * as ax from "./ax";
import type { LocalConfig } from "./config";
import type { DevStores } from "./dev-stores";
import { leaveHuddle, startHuddle, useBlackHoleInSlack } from "./huddle";
import type { Ledger } from "./ledger";
import type { Restorer } from "./restore";
import { speak } from "./mac";
import { callFolder, micStemBytes } from "./media";
import {
  CAPTION_SEEN_MS,
  CAPTIONS_ON_MS,
  MIN_CAPTION_SEGMENTS,
  TRAY_ITEM_SHOWN_MS,
  SPAWN_LIMIT_MS,
  TRAY_PRESS_MS,
  UPLOAD_MS,
} from "./timers";
import { holdsFor, waitFor } from "./wait";

/** Plain sentences with pauses between them, so Slack cuts one caption row per sentence. */
const SENTENCES = [
  "This is the lifefs live pass. The first caption line.",
  "The second caption line follows a short pause.",
  "The third caption line closes the opening.",
] as const;

export const HUDDLE_STEPS = ["huddle detected", "captions", "stems", "tray Stop"] as const;

export async function runHuddle(
  ledger: Ledger,
  config: LocalConfig,
  restorer: Restorer,
  stores: DevStores,
): Promise<void> {
  let huddleId: string | undefined;
  await ledger.run("huddle detected", async (evidence) => {
    huddleId = (await startHuddle(config, stores, restorer, evidence)).huddleId;
  });
  if (huddleId === undefined) throw new Error("the detected step gave no huddle");
  const id = huddleId;
  await ledger.run("captions", (evidence) => captions(stores, id, evidence));
  await ledger.run("stems", (evidence) => stems(stores, id, evidence));
  await ledger.run("tray Stop", (evidence) => trayStop(stores, id, evidence));
}

/** Speaks one sentence and waits for the caption row it makes; gives the delay. */
async function speakAndSee(stores: DevStores, huddleId: string, sentence: string): Promise<number> {
  const before = stores.outbox.linesOf(huddleId, "row").length;
  const spokenAt = Date.now();
  await speak(sentence);
  await waitFor("a new caption row", CAPTION_SEEN_MS, () =>
    Promise.resolve(stores.outbox.linesOf(huddleId, "row").length > before ? true : undefined),
  );
  return Date.now() - spokenAt;
}

async function captions(stores: DevStores, huddleId: string, evidence: string[]): Promise<void> {
  // Slack drops speech until its captions are on; the reader writes the panel's language line then.
  const waitStartedAt = Date.now();
  const language = await waitFor("the captions language line", CAPTIONS_ON_MS, () =>
    Promise.resolve(stores.outbox.linesOf(huddleId, "language")[0]),
  );
  evidence.push(
    `captions on (outbox row ${String(language.id)}) ${String(Date.now() - waitStartedAt)} ms into the step`,
  );
  // After the reader's press of the Captions tab, which would close Slack's open audio menu.
  await useBlackHoleInSlack(evidence);
  for (const [index, sentence] of SENTENCES.slice(0, MIN_CAPTION_SEGMENTS).entries()) {
    const delayMs = await speakAndSee(stores, huddleId, sentence);
    evidence.push(`caption row ${String(index + 1)} seen ${String(delayMs)} ms after speech began`);
  }
}

async function stems(stores: DevStores, huddleId: string, evidence: string[]): Promise<void> {
  const folder = await waitFor("the call folder", SPAWN_LIMIT_MS, () => callFolder(huddleId));
  const bytes = await waitFor("mic stem bytes", SPAWN_LIMIT_MS, async () => {
    const total = await micStemBytes(folder);
    return total > 0 ? total : undefined;
  });
  await waitFor("the capture_started line", UPLOAD_MS, () =>
    Promise.resolve(stores.outbox.hasCaptureStarted(huddleId) ? true : undefined),
  );
  evidence.push(
    `call folder ${folder.split("/").at(-1) ?? ""}, mic stems ${String(bytes)} bytes, capture_started in the outbox`,
  );
}

/** Presses the tray's Stop, checks the stop held everywhere, then leaves the huddle. */
async function trayStop(stores: DevStores, huddleId: string, evidence: string[]): Promise<void> {
  // The item shows only after the desktop's next live-calls read.
  let lastMiss = "";
  const pressed = await waitFor("the tray's Stop recording item", TRAY_ITEM_SHOWN_MS, async () => {
    try {
      return await ax.pressTrayStop(TRAY_PRESS_MS);
    } catch (error) {
      lastMiss = error instanceof Error ? error.message : String(error);
      return undefined;
    }
  }).catch((error: unknown) => {
    throw new Error(`${error instanceof Error ? error.message : String(error)}; last: ${lastMiss}`);
  });
  evidence.push(`pressed the tray's Stop recording in ${String(pressed.elapsedMs)} ms`);
  const stopped = await waitFor("the recording_stopped line", UPLOAD_MS, () =>
    Promise.resolve(stores.outbox.linesOf(huddleId, "recording_stopped")[0]),
  );
  evidence.push(`outbox row ${String(stopped.id)}: recording_stopped`);
  const state = stores.outbox.readerState();
  evidence.push(`reader state huddle=${state?.huddle ?? "(none)"}`);
  if (state?.huddle !== "stopped") throw new Error("the reader state is not stopped");
  const call = await waitFor("the server to end the call", UPLOAD_MS, async () => {
    const facts = await stores.server.callOf(huddleId);
    return facts?.state === "ended" ? facts : undefined;
  });
  evidence.push(`server call ${call.id} ended, reason ${call.reason ?? "(none)"}`);
  if (call.reason !== "user_stopped")
    throw new Error(`the end reason is ${call.reason ?? "(none)"}`);
  const rowsAtStop = stores.outbox.linesOf(huddleId, "row").length;
  const spoken = speak("A line after the stop must not reach lifefs.");
  await Promise.all([
    spoken,
    holdsFor("a caption row after the Stop", CAPTION_SEEN_MS, () =>
      Promise.resolve(stores.outbox.linesOf(huddleId, "row").length > rowsAtStop),
    ),
  ]);
  evidence.push(`no caption row in the ${String(CAPTION_SEEN_MS)} ms after the Stop`);
  await leaveHuddle(evidence);
}
