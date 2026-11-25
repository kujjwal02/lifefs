// The wait loop of the live pass. It polls every 250 ms, not the 1 s of `until` in ../log, because
// the report times each step and a 1 s poll adds up to 1 s to every figure.

import { sleep } from "../log";

const POLL_MS = 250;

const NO_ANSWER = Symbol("no answer before the deadline");

/** The probe's answer, or NO_ANSWER when the deadline comes first, so a hung probe cannot hold the
 * wait past it. The probe keeps running; its child has its own timeout. */
async function answerBefore<T>(
  probe: Promise<T>,
  deadlineAt: number,
): Promise<T | typeof NO_ANSWER> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<typeof NO_ANSWER>((resolve) => {
    timer = setTimeout(
      () => {
        resolve(NO_ANSWER);
      },
      Math.max(0, deadlineAt - Date.now()),
    );
  });
  try {
    return await Promise.race([probe, deadline]);
  } finally {
    clearTimeout(timer);
  }
}

const pause = (untilAt: number): Promise<void> =>
  sleep(Math.max(0, Math.min(POLL_MS, untilAt - Date.now())));

export async function waitFor<T>(
  what: string,
  deadlineMs: number,
  probe: () => Promise<T | undefined>,
): Promise<T> {
  const giveUpAt = Date.now() + deadlineMs;
  for (;;) {
    const found = await answerBefore(probe(), giveUpAt);
    if (found !== NO_ANSWER && found !== undefined) return found;
    if (Date.now() >= giveUpAt) {
      const hung = found === NO_ANSWER ? " (the last check had not answered)" : "";
      throw new Error(`gave up after ${String(deadlineMs)} ms waiting for ${what}${hung}`);
    }
    await pause(giveUpAt);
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
    // A check still running at the window's end saw nothing in time; the window held.
    if ((await answerBefore(isBroken(), endAt)) === true) throw new Error(`saw ${what}`);
    await pause(endAt);
  }
}
