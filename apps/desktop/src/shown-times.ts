// How a window words a moment: in the zone the server writes notes in, as the desktop caches it
// (decision 127). Stored and sent times stay UTC; only the words carry the zone.

import { zoneLabel, zoneOffsetMs } from "@lifefs/ui";

const DAY_MS = 24 * 60 * 60 * 1000;

/** Every way a window shows a time, in one zone. Make it with `shownTimes`. */
export interface ShownTimes {
  /** "UTC+05:30", the zone label at `atMs`, which follows a clock change. A page that states
   * the zone once, in a heading, shows this. */
  readonly zoneLabel: (atMs: number) => string;
  /** "15:40 UTC+05:30". */
  readonly clock: (utc: string) => string;
  /** "15:40", without the zone, for dense rows. */
  readonly hourMinute: (utc: string) => string;
  /** "15:34:40" under a heading whose zone label is `headingLabel`, else "15:34:40 UTC+01:00",
   * so a time on the other side of a clock change never borrows the heading's label. */
  readonly secondsUnder: (utc: string, headingLabel: string) => string;
  /** "15:40" under a heading whose zone label is `headingLabel`, else "15:40 UTC+01:00". */
  readonly hourMinuteUnder: (utc: string, headingLabel: string) => string;
  /** "19 Nov, 15:34:40 UTC+05:30". Logs and journeys carry the date; rows show `secondsUnder`. */
  readonly stamp: (utc: string) => string;
  /** "19 Nov 2026". */
  readonly date: (utc: string) => string;
  /** "24 Nov, 11:48 UTC+05:30". */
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

type MomentWords = Pick<
  ShownTimes,
  | "zoneLabel"
  | "clock"
  | "hourMinute"
  | "secondsUnder"
  | "hourMinuteUnder"
  | "stamp"
  | "date"
  | "dayClock"
  | "longDay"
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
  const label = (atMs: number) => zoneLabel(timeZone, atMs);
  // Each word builds the moment once and labels it with the zone's offset at that moment.
  const labelled = (utc: string, words: (moment: Date) => string) => {
    const moment = new Date(utc);
    return `${words(moment)} ${label(moment.getTime())}`;
  };
  const under = (utc: string, headingLabel: string, shape: Intl.DateTimeFormat) => {
    const moment = new Date(utc);
    const own = label(moment.getTime());
    const text = shape.format(moment);
    return own === headingLabel ? text : `${text} ${own}`;
  };
  return {
    zoneLabel: label,
    clock: (utc) => labelled(utc, (moment) => clockFormat.format(moment)),
    hourMinute: (utc) => clockFormat.format(new Date(utc)),
    secondsUnder: (utc, headingLabel) => under(utc, headingLabel, secondsFormat),
    hourMinuteUnder: (utc, headingLabel) => under(utc, headingLabel, clockFormat),
    stamp: (utc) => labelled(utc, (moment) => stampFormat.format(moment)),
    date: (utc) => dateFormat.format(new Date(utc)),
    // Two formats joined by hand, since engines differ on the joiner ("," or "at").
    dayClock: (utc) =>
      labelled(utc, (moment) => `${dayMonthFormat.format(moment)}, ${clockFormat.format(moment)}`),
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
      const wallMs = nowMs + zoneOffsetMs(timeZone, nowMs);
      return DAY_MS - (((wallMs % DAY_MS) + DAY_MS) % DAY_MS);
    },
  };
}

/** The formatters for `timeZone`, which the caller checked against this engine's zone database. */
export function shownTimes(timeZone: string): ShownTimes {
  return { ...momentWords(timeZone), ...dayWords(timeZone) };
}
