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
  // A check that throws is retried: the page or the CLI may not be ready yet. The last error
  // goes into the timeout, so a bad check does not read as a slow one.
  let lastError: unknown;
  for (;;) {
    const found = await check().catch((error: unknown) => {
      lastError = error;
      return undefined;
    });
    if (found) return found;
    if (Date.now() > deadlineMs) {
      const cause = lastError instanceof Error ? `; last error: ${lastError.message}` : "";
      throw new Error(`timed out after ${String(timeoutMs)} ms: ${what}${cause}`);
    }
    await sleep(1000);
  }
}
