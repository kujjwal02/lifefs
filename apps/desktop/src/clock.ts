import { useEffect, useState } from "react";
import { useShownTimes } from "./shell/shown-zone";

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

// A tick a moment after midnight lands on the new day even if the timer fires a little early.
const PAST_MIDNIGHT_MS = 1_000;

/**
 * The time now, updated once just after each midnight in the shown zone. Day labels ("Today",
 * "Yesterday") read it, so they roll over at midnight without a render each minute.
 */
export function useDayClockMs(): number {
  const { untilMidnightMs } = useShownTimes();
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const readClock = () => {
      setNowMs(Date.now());
    };
    const timer = setTimeout(readClock, untilMidnightMs(nowMs) + PAST_MIDNIGHT_MS);
    // A timer does not fire on time across Mac sleep, so the clock is read again on wake.
    window.addEventListener("focus", readClock);
    document.addEventListener("visibilitychange", readClock);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", readClock);
      document.removeEventListener("visibilitychange", readClock);
    };
  }, [nowMs, untilMidnightMs]);
  return nowMs;
}
