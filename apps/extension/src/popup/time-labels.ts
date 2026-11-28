// How the popup words a time: a span as "12 s", a moment as a clock time in the zone the app
// sends (decision 127), with the zone label every surface shows, such as "15:40 UTC+05:30".

import { zoneLabel } from "@lifefs/ui";

// One formatter per zone and shape: the popup redraws each second, and the zone rarely changes.
// Each cache is keyed by zone alone, so each holds one shape. Bound: one entry per zone the popup
// has shown since it opened, one or two in practice; the popup page closes with its caches.
const clocks = new Map<string, Intl.DateTimeFormat>();
const stamps = new Map<string, Intl.DateTimeFormat>();

function formatter(
  cache: Map<string, Intl.DateTimeFormat>,
  timeZone: string,
  options: Intl.DateTimeFormatOptions,
): Intl.DateTimeFormat {
  const cached = cache.get(timeZone);
  if (cached !== undefined) return cached;
  const made = new Intl.DateTimeFormat("en-GB", { ...options, timeZone });
  cache.set(timeZone, made);
  return made;
}

function hourMinute(atMs: number, timeZone: string): string {
  return formatter(clocks, timeZone, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(atMs);
}

/** "15:40 UTC+05:30". `timeZone` is a zone the worker checked. */
export function clockLabel(atMs: number, timeZone: string): string {
  return `${hourMinute(atMs, timeZone)} ${zoneLabel(timeZone, atMs)}`;
}

/** "15:40" under a heading whose zone label is `headingLabel`, or "15:40 UTC+01:00" for a time
 * on the other side of a clock change, so no row borrows a label that is wrong for it. */
export function rowClockLabel(atMs: number, timeZone: string, headingLabel: string): string {
  return zoneLabel(timeZone, atMs) === headingLabel
    ? hourMinute(atMs, timeZone)
    : clockLabel(atMs, timeZone);
}

/** "28 Nov 2026, 15:40:12 UTC+05:30", for the debug report. */
export function stampLabel(atMs: number, timeZone: string): string {
  const stamp = formatter(stamps, timeZone, { dateStyle: "medium", timeStyle: "medium" });
  return `${stamp.format(atMs)} ${zoneLabel(timeZone, atMs)}`;
}

export function sinceLabel(fromMs: number, nowMs: number): string {
  const seconds = Math.max(0, Math.round((nowMs - fromMs) / 1000));
  if (seconds < 60) return `${String(seconds)} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${String(minutes)} min`;
  return `${String(Math.floor(minutes / 60))} h ${String(minutes % 60)} min`;
}
