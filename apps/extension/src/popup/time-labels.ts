// How the popup words a time: a span as "12 s", a moment as a clock time in the zone the app
// sends (decision 127), with the zone's short name, such as "15:40 IST".

// One formatter per zone and shape: the popup redraws each second, and the zone rarely changes.
const clocks = new Map<string, Intl.DateTimeFormat>();
const stamps = new Map<string, Intl.DateTimeFormat>();
const zoneNames = new Map<string, Intl.DateTimeFormat>();

// en-IN names zones the way the menu bar's zone database does for the owner's zone ("IST"); for a
// zone it has no short name for, it writes the offset ("GMT+1"), which still reads unambiguously.
function zoneNameIn(timeZone: string, atMs: number): string {
  const names = formatter(zoneNames, "en-IN", timeZone, { timeZoneName: "short" });
  const parts = names.formatToParts(atMs);
  return parts.find((part) => part.type === "timeZoneName")?.value ?? timeZone;
}

function formatter(
  cache: Map<string, Intl.DateTimeFormat>,
  locale: string,
  timeZone: string,
  options: Intl.DateTimeFormatOptions,
): Intl.DateTimeFormat {
  const cached = cache.get(timeZone);
  if (cached !== undefined) return cached;
  const made = new Intl.DateTimeFormat(locale, { ...options, timeZone });
  cache.set(timeZone, made);
  return made;
}

/** "15:40 IST". `timeZone` is a zone the worker checked. */
export function clockLabel(atMs: number, timeZone: string): string {
  const clock = formatter(clocks, "en-GB", timeZone, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  return `${clock.format(atMs)} ${zoneNameIn(timeZone, atMs)}`;
}

/** "28 Nov 2026, 15:40:12 IST", for the debug report. */
export function stampLabel(atMs: number, timeZone: string): string {
  const stamp = formatter(stamps, "en-GB", timeZone, { dateStyle: "medium", timeStyle: "medium" });
  return `${stamp.format(atMs)} ${zoneNameIn(timeZone, atMs)}`;
}

export function sinceLabel(fromMs: number, nowMs: number): string {
  const seconds = Math.max(0, Math.round((nowMs - fromMs) / 1000));
  if (seconds < 60) return `${String(seconds)} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${String(minutes)} min`;
  return `${String(Math.floor(minutes / 60))} h ${String(minutes % 60)} min`;
}
