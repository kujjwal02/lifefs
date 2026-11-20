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
