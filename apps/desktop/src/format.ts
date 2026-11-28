// Spans and paths as the user reads them. Moments go through `ShownTimes`, which carries the
// zone.

/** "23 min" or "1 h 05 min" since `utc`. */
export function elapsed(utc: string, nowMs: number): string {
  const minutes = Math.max(0, Math.floor((nowMs - Date.parse(utc)) / 60_000));
  if (minutes < 60) return `${String(minutes)} min`;
  const hours = Math.floor(minutes / 60);
  return `${String(hours)} h ${String(minutes % 60).padStart(2, "0")} min`;
}

/** "45 s", "12 min" or "1 h 05 min": how long someone spoke. */
export function talkTime(spokenMs: number): string {
  const seconds = Math.round(spokenMs / 1000);
  if (seconds < 60) return `${String(seconds)} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${String(minutes)} min`;
  return `${String(Math.floor(minutes / 60))} h ${String(minutes % 60).padStart(2, "0")} min`;
}

/** Shows a path under the home folder with `~`, the way a Finder user reads it. */
export function shortPath(path: string): string {
  return path.replace(/^\/Users\/[^/]+/, "~");
}
