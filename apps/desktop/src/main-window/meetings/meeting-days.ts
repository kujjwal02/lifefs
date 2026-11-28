// Calendar days for meeting lists, in the shown zone. Stored times stay UTC; only the grouping and
// the labels carry the zone.
import type { ShownTimes } from "../../shown-times";
import type { MeetingSummary } from "../client/schema";

/** "15:40 to 16:10 UTC+05:30", or "From 15:40 UTC+05:30" while the meeting has no end. */
export function meetingTimeRange(meeting: MeetingSummary, times: ShownTimes): string {
  if (meeting.ended_at === null) return `From ${times.clock(meeting.started_at)}`;
  return `${times.hourMinute(meeting.started_at)} to ${times.clock(meeting.ended_at)}`;
}

interface MeetingDay {
  readonly dayKey: string;
  readonly meetings: readonly MeetingSummary[];
}

/** Groups meetings by day and keeps the order the server sent (newest first). */
export function meetingsByDay(
  meetings: readonly MeetingSummary[],
  times: ShownTimes,
): MeetingDay[] {
  const days: { dayKey: string; meetings: MeetingSummary[] }[] = [];
  for (const meeting of meetings) {
    const dayKey = times.dayKey(Date.parse(meeting.started_at));
    const lastDay = days.at(-1);
    if (lastDay?.dayKey === dayKey) lastDay.meetings.push(meeting);
    else days.push({ dayKey, meetings: [meeting] });
  }
  return days;
}
