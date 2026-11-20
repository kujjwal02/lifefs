import type { MeetingSummary } from "../client/schema";

/** The title a screen shows. An untitled or blank title reads "Untitled meeting". */
export function meetingTitle(meeting: Pick<MeetingSummary, "title">): string {
  const title = meeting.title?.trim() ?? "";
  return title === "" ? "Untitled meeting" : title;
}
