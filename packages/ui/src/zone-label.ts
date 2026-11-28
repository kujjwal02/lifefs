// The one zone label every surface shows (decision 127): "UTC" at offset zero, else "UTC+05:30"
// or "UTC-04:00", with ":SS" only for an offset with seconds. The menu bar and the CLI write the
// same label in Rust (`ShownZone`). An abbreviation such as IST or BST comes from a zone
// database's names, which ICU and jiff write differently; the offset is the same number in every
// engine, so it is computed here from the wall clock rather than read from Intl's zone names.

// One formatter per zone: windows redraw each second, and the zone rarely changes.
const wallClocks = new Map<string, Intl.DateTimeFormat>();

function wallClock(timeZone: string): Intl.DateTimeFormat {
  const cached = wallClocks.get(timeZone);
  if (cached !== undefined) return cached;
  const made = new Intl.DateTimeFormat("en-GB", {
    timeZone,
    hourCycle: "h23",
    year: "numeric",
    month: "numeric",
    day: "numeric",
    hour: "numeric",
    minute: "numeric",
    second: "numeric",
  });
  wallClocks.set(timeZone, made);
  return made;
}

/** The wall clock of `timeZone` at `atMs` minus UTC's, in whole seconds as milliseconds.
 * `timeZone` is a zone the caller checked against this engine's zone database. */
export function zoneOffsetMs(timeZone: string, atMs: number): number {
  const parts = wallClock(timeZone).formatToParts(atMs);
  const part = (type: Intl.DateTimeFormatPartTypes) =>
    Number(parts.find((found) => found.type === type)?.value ?? 0);
  const wallMs = Date.UTC(
    part("year"),
    part("month") - 1,
    part("day"),
    part("hour"),
    part("minute"),
    part("second"),
  );
  return wallMs - Math.floor(atMs / 1000) * 1000;
}

const pad = (value: number) => String(value).padStart(2, "0");

/** "UTC+05:30", the label of `timeZone` at `atMs`, which follows a clock change. */
export function zoneLabel(timeZone: string, atMs: number): string {
  const totalS = Math.round(zoneOffsetMs(timeZone, atMs) / 1000);
  if (totalS === 0) return "UTC";
  const sign = totalS < 0 ? "-" : "+";
  const absS = Math.abs(totalS);
  const hoursMinutes = `UTC${sign}${pad(Math.floor(absS / 3600))}:${pad(Math.floor(absS / 60) % 60)}`;
  return absS % 60 === 0 ? hoursMinutes : `${hoursMinutes}:${pad(absS % 60)}`;
}
