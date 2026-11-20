// IST calendar days for meeting lists. Stored times stay UTC; only the grouping and labels are IST.
import { istHourMinute } from "../../format";
import type { MeetingSummary } from "../client/schema";

const DAY_MS = 24 * 60 * 60 * 1000;

/** Day labels change at IST midnight; a one minute clock tick moves them at most a minute late. */
export const DAY_LABEL_TICK_MS = 60_000;

// en-CA prints year-month-day, so the key sorts and compares as text.
const dayKeyFormat = new Intl.DateTimeFormat("en-CA", {
  timeZone: "Asia/Kolkata",
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
});

const dayLabelFormat = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  weekday: "short",
  day: "numeric",
  month: "short",
});

/** "2026-11-19", the IST calendar day of an instant. */
export function istDayKey(atMs: number): string {
  return dayKeyFormat.format(new Date(atMs));
}

/** The IST day keys of the `dayCount` days before today, newest first. IST has no clock change. */
export function earlierDayKeys(nowMs: number, dayCount: number): string[] {
  return Array.from({ length: dayCount }, (_, index) => istDayKey(nowMs - (index + 1) * DAY_MS));
}

/** "Today", "Yesterday" or "Thu 19 Nov". */
export function istDayLabel(utc: string, nowMs: number): string {
  const dayKey = istDayKey(Date.parse(utc));
  if (dayKey === istDayKey(nowMs)) return "Today";
  if (dayKey === istDayKey(nowMs - DAY_MS)) return "Yesterday";
  return dayLabelFormat.format(new Date(utc));
}

/** "15:40 to 16:10 IST", or "From 15:40 IST" while the meeting has no end. */
export function istTimeRange(meeting: MeetingSummary): string {
  const start = istHourMinute(meeting.started_at);
  if (meeting.ended_at === null) return `From ${start} IST`;
  return `${start} to ${istHourMinute(meeting.ended_at)} IST`;
}

export interface MeetingDay {
  readonly dayKey: string;
  readonly meetings: readonly MeetingSummary[];
}

/** Groups meetings by IST day and keeps the order the server sent (newest first). */
export function meetingsByDay(meetings: readonly MeetingSummary[]): MeetingDay[] {
  const days: { dayKey: string; meetings: MeetingSummary[] }[] = [];
  for (const meeting of meetings) {
    const dayKey = istDayKey(Date.parse(meeting.started_at));
    const lastDay = days.at(-1);
    if (lastDay?.dayKey === dayKey) lastDay.meetings.push(meeting);
    else days.push({ dayKey, meetings: [meeting] });
  }
  return days;
}
