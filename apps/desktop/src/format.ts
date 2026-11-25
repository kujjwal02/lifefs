// Times shown to the user are IST. Stored and sent times stay UTC.
const clock = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});

/** "15:40 IST". */
export function istClock(utc: string): string {
  return `${clock.format(new Date(utc))} IST`;
}

/** "15:40", the IST clock without the zone label, for dense rows. */
export function istHourMinute(utc: string): string {
  return clock.format(new Date(utc));
}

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

const stamp = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  day: "2-digit",
  month: "short",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});

const timeOfDay = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});

/** "15:34:40", the IST time of day. */
export function istSeconds(utc: string): string {
  return timeOfDay.format(new Date(utc));
}

/** "19 Nov, 15:34:40 IST". Logs and journeys carry the date; rows show `istSeconds`. */
export function istStamp(utc: string): string {
  return `${stamp.format(new Date(utc))} IST`;
}

const date = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  day: "numeric",
  month: "short",
  year: "numeric",
});

/** "19 Nov 2026", the IST calendar date. */
export function istDate(utc: string): string {
  return date.format(new Date(utc));
}

const dayMonth = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  day: "numeric",
  month: "short",
});

/**
 * "24 Nov, 11:48 IST", the IST day and clock. Two formats joined by hand, since engines differ
 * on the joiner between date and time ("," or "at").
 */
export function istDayClock(utc: string): string {
  const moment = new Date(utc);
  return `${dayMonth.format(moment)}, ${clock.format(moment)} IST`;
}

/** Shows a path under the home folder with `~`, the way a Finder user reads it. */
export function shortPath(path: string): string {
  return path.replace(/^\/Users\/[^/]+/, "~");
}
