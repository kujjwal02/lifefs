// How a window words a moment: in the zone the server writes notes in, as the desktop caches it
// (decision 127). Stored and sent times stay UTC; only the words carry the zone.

/** The zone before the desktop has read the server's settings, and in a plain browser preview. */
export const UTC_ZONE = "UTC";

const DAY_MS = 24 * 60 * 60 * 1000;

/** Every way a window shows a time, in one zone. Make it with `shownTimes`. */
export interface ShownTimes {
  /** The IANA name. */
  readonly timeZone: string;
  /** "IST", the zone's short name at `atMs`, which follows a clock change. */
  readonly zoneName: (atMs: number) => string;
  /** "15:40 IST". */
  readonly clock: (utc: string) => string;
  /** "15:40", without the zone, for dense rows. */
  readonly hourMinute: (utc: string) => string;
  /** "15:34:40". */
  readonly seconds: (utc: string) => string;
  /** "19 Nov, 15:34:40 IST". Logs and journeys carry the date; rows show `seconds`. */
  readonly stamp: (utc: string) => string;
  /** "19 Nov 2026". */
  readonly date: (utc: string) => string;
  /** "24 Nov, 11:48 IST". */
  readonly dayClock: (utc: string) => string;
  /** "Thursday 19 November", the day of `atMs` written out. */
  readonly longDay: (atMs: number) => string;
  /** "2026-11-19", the calendar day of `atMs`. Keys sort and compare as text. */
  readonly dayKey: (atMs: number) => string;
  /** The day keys of the `dayCount` days before today, newest first. */
  readonly earlierDayKeys: (nowMs: number, dayCount: number) => string[];
  /** "Today", "Yesterday" or "Thu 19 Nov". */
  readonly dayLabel: (utc: string, nowMs: number) => string;
  /** Milliseconds from `nowMs` to the next midnight. */
  readonly untilMidnightMs: (nowMs: number) => number;
}

function format(timeZone: string, options: Intl.DateTimeFormatOptions, locale = "en-GB") {
  return new Intl.DateTimeFormat(locale, { ...options, timeZone, hourCycle: "h23" });
}

/** The day key `days` calendar days before `dayKey`. Calendar arithmetic, so a clock change in
 * between skips no day. */
function keyBefore(dayKey: string, days: number): string {
  const [year = 0, month = 1, day = 1] = dayKey.split("-").map(Number);
  return new Date(Date.UTC(year, month - 1, day - days)).toISOString().slice(0, 10);
}

/** The zone's wall clock at `atMs` minus UTC's, whole seconds, read from `wall`'s parts. */
function offsetMs(wall: Intl.DateTimeFormat, atMs: number): number {
  const parts = wall.formatToParts(atMs);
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

type MomentWords = Pick<
  ShownTimes,
  "zoneName" | "clock" | "hourMinute" | "seconds" | "stamp" | "date" | "dayClock" | "longDay"
>;

function momentWords(timeZone: string): MomentWords {
  const clockFormat = format(timeZone, { hour: "2-digit", minute: "2-digit" });
  const secondsFormat = format(timeZone, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  const stampFormat = format(timeZone, {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  const dateFormat = format(timeZone, { day: "numeric", month: "short", year: "numeric" });
  const dayMonthFormat = format(timeZone, { day: "numeric", month: "short" });
  const longDayFormat = format(timeZone, { weekday: "long", day: "numeric", month: "long" });
  // en-IN names the owner's zone "IST" and writes an offset ("GMT+1") for a zone it has no short
  // name for, so every label reads unambiguously.
  const zoneNameFormat = format(timeZone, { timeZoneName: "short" }, "en-IN");
  const zoneName = (atMs: number) =>
    zoneNameFormat.formatToParts(atMs).find((part) => part.type === "timeZoneName")?.value ??
    timeZone;
  const withZone = (text: string, moment: Date) => `${text} ${zoneName(moment.getTime())}`;
  return {
    zoneName,
    clock: (utc) => withZone(clockFormat.format(new Date(utc)), new Date(utc)),
    hourMinute: (utc) => clockFormat.format(new Date(utc)),
    seconds: (utc) => secondsFormat.format(new Date(utc)),
    stamp: (utc) => withZone(stampFormat.format(new Date(utc)), new Date(utc)),
    date: (utc) => dateFormat.format(new Date(utc)),
    // Two formats joined by hand, since engines differ on the joiner ("," or "at").
    dayClock: (utc) => {
      const moment = new Date(utc);
      return withZone(`${dayMonthFormat.format(moment)}, ${clockFormat.format(moment)}`, moment);
    },
    longDay: (atMs) => longDayFormat.format(atMs),
  };
}

type DayWords = Pick<ShownTimes, "dayKey" | "earlierDayKeys" | "dayLabel" | "untilMidnightMs">;

function dayWords(timeZone: string): DayWords {
  // en-CA prints year-month-day.
  const dayKeyFormat = format(
    timeZone,
    { year: "numeric", month: "2-digit", day: "2-digit" },
    "en-CA",
  );
  const dayLabelFormat = format(timeZone, { weekday: "short", day: "numeric", month: "short" });
  const wallFormat = format(timeZone, {
    year: "numeric",
    month: "numeric",
    day: "numeric",
    hour: "numeric",
    minute: "numeric",
    second: "numeric",
  });
  const dayKey = (atMs: number) => dayKeyFormat.format(atMs);
  return {
    dayKey,
    earlierDayKeys: (nowMs, dayCount) => {
      const today = dayKey(nowMs);
      return Array.from({ length: dayCount }, (_, index) => keyBefore(today, index + 1));
    },
    dayLabel: (utc, nowMs) => {
      const key = dayKey(Date.parse(utc));
      const today = dayKey(nowMs);
      if (key === today) return "Today";
      if (key === keyBefore(today, 1)) return "Yesterday";
      return dayLabelFormat.format(new Date(utc));
    },
    // On the night of a clock change this is off by the change; the day clock reads the time
    // again when its timer fires and sets the next one from there.
    untilMidnightMs: (nowMs) => {
      const wallMs = nowMs + offsetMs(wallFormat, nowMs);
      return DAY_MS - (((wallMs % DAY_MS) + DAY_MS) % DAY_MS);
    },
  };
}

/** The formatters for `timeZone`, which the caller checked against this engine's zone database. */
export function shownTimes(timeZone: string): ShownTimes {
  return { timeZone, ...momentWords(timeZone), ...dayWords(timeZone) };
}
