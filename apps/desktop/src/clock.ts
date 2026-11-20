import { useEffect, useState } from "react";

/**
 * The time now, updated every `tickMs`. Render reads the clock from state because React
 * components must render the same output for the same state.
 */
export function useClockMs(tickMs: number): number {
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => {
      setNowMs(Date.now());
    }, tickMs);
    return () => {
      clearInterval(timer);
    };
  }, [tickMs]);
  return nowMs;
}

const DAY_MS = 24 * 60 * 60 * 1000;
// IST is UTC+5:30 all year, with no clock change.
const IST_OFFSET_MS = (5 * 60 + 30) * 60 * 1000;
// A tick a moment after midnight lands on the new day even if the timer fires a little early.
const PAST_MIDNIGHT_MS = 1_000;

/** Milliseconds from `nowMs` to the next IST midnight. */
function untilIstMidnightMs(nowMs: number): number {
  const istMs = nowMs + IST_OFFSET_MS;
  return DAY_MS - (((istMs % DAY_MS) + DAY_MS) % DAY_MS);
}

/**
 * The time now, updated once just after each IST midnight. Day labels ("Today", "Yesterday")
 * read it, so they roll over at midnight without a render each minute.
 */
export function useIstDayClockMs(): number {
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const readClock = () => {
      setNowMs(Date.now());
    };
    const timer = setTimeout(readClock, untilIstMidnightMs(nowMs) + PAST_MIDNIGHT_MS);
    // A timer does not fire on time across Mac sleep, so the clock is read again on wake.
    window.addEventListener("focus", readClock);
    document.addEventListener("visibilitychange", readClock);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", readClock);
      document.removeEventListener("visibilitychange", readClock);
    };
  }, [nowMs]);
  return nowMs;
}
