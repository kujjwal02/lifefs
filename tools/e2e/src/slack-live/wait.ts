// The wait loop of the live pass. It polls every 250 ms, not the 1 s of `until` in ../log, because
// the report times each step and a 1 s poll adds up to 1 s to every figure.

import { sleep } from "../log";

const POLL_MS = 250;

export async function waitFor<T>(
  what: string,
  deadlineMs: number,
  probe: () => Promise<T | undefined>,
): Promise<T> {
  const giveUpAt = Date.now() + deadlineMs;
  for (;;) {
    const found = await probe();
    if (found !== undefined) return found;
    if (Date.now() >= giveUpAt) {
      throw new Error(`gave up after ${String(deadlineMs)} ms waiting for ${what}`);
    }
    await sleep(POLL_MS);
  }
}

/** Holds for the whole window and fails at the first sight of what must not come. */
export async function holdsFor(
  what: string,
  windowMs: number,
  isBroken: () => Promise<boolean>,
): Promise<void> {
  const endAt = Date.now() + windowMs;
  while (Date.now() < endAt) {
    if (await isBroken()) throw new Error(`saw ${what}`);
    await sleep(POLL_MS);
  }
}
