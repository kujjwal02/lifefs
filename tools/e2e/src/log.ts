const istClock = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

// Console times are IST. Stored and reported times stay UTC.
export function step(message: string): void {
  console.log(`${istClock.format(new Date())} IST  ${message}`);
}

export const sleep = (ms: number): Promise<void> =>
  new Promise((resolve) => setTimeout(resolve, ms));

// Polls until the check returns a value. Every wait has a deadline so a stuck screen fails the run.
export async function until<T>(
  what: string,
  timeoutMs: number,
  check: () => Promise<T | undefined | null | false>,
): Promise<T> {
  const deadlineMs = Date.now() + timeoutMs;
  for (;;) {
    const found = await check().catch(() => undefined);
    if (found) return found;
    if (Date.now() > deadlineMs)
      throw new Error(`timed out after ${String(timeoutMs)} ms: ${what}`);
    await sleep(1000);
  }
}
