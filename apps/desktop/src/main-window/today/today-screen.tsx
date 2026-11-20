import { AsyncView, Button } from "@lifefs/ui";
import type { ReactNode } from "react";
import { useClockMs } from "../../clock";
import { useMeetings } from "../client/queries";
import type { MeetingPage, MeetingSummary } from "../client/schema";
import {
  DAY_LABEL_TICK_MS,
  earlierDayKeys,
  istDayKey,
  istDayLabel,
  meetingsByDay,
} from "../meetings/ist-day";
import { meetingListState } from "../meetings/meeting-list-state";
import { MeetingList, MeetingRow } from "../meetings/meeting-row";
import { meetingView, useNavigation } from "../view";
import { LiveCallRows } from "./live-call-rows";

const EARLIER_DAY_COUNT = 6;

const todayDate = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Kolkata",
  weekday: "long",
  day: "numeric",
  month: "long",
});

interface RecentMeetings {
  readonly today: readonly MeetingSummary[];
  readonly earlierThisWeek: readonly MeetingSummary[];
}

/** Today reads only the first page: a week of meetings fits in it. */
function recentMeetings(pages: readonly MeetingPage[], nowMs: number): RecentMeetings {
  const firstPage = pages[0]?.meetings ?? [];
  const todayKey = istDayKey(nowMs);
  const earlierKeys = new Set(earlierDayKeys(nowMs, EARLIER_DAY_COUNT));
  const dayKeyOf = (meeting: MeetingSummary) => istDayKey(Date.parse(meeting.started_at));
  return {
    today: firstPage.filter((meeting) => dayKeyOf(meeting) === todayKey),
    earlierThisWeek: firstPage.filter((meeting) => earlierKeys.has(dayKeyOf(meeting))),
  };
}

function TodayMeetings({
  meetings,
  onOpen,
}: {
  readonly meetings: readonly MeetingSummary[];
  readonly onOpen: (meetingId: string) => void;
}) {
  return (
    <section className="flex flex-col gap-2">
      <h2 className="text-caption font-medium text-muted">Today</h2>
      {meetings.length === 0 ? (
        <p className="rounded-md border border-line bg-surface px-3 py-3 text-body text-muted">
          No meetings yet today. A meeting appears here a few minutes after its call ends.
        </p>
      ) : (
        <MeetingList label="Today's meetings">
          {meetings.map((meeting) => (
            <MeetingRow key={meeting.id} meeting={meeting} onOpen={onOpen} />
          ))}
        </MeetingList>
      )}
    </section>
  );
}

function EarlierThisWeek({
  meetings,
  nowMs,
  onOpen,
}: {
  readonly meetings: readonly MeetingSummary[];
  readonly nowMs: number;
  readonly onOpen: (meetingId: string) => void;
}) {
  if (meetings.length === 0) return null;
  return (
    <section className="flex flex-col gap-3">
      <h2 className="text-title">Earlier this week</h2>
      {meetingsByDay(meetings).map((day) => {
        const firstMeeting = day.meetings[0];
        if (firstMeeting === undefined) return null;
        const dayLabel = istDayLabel(firstMeeting.started_at, nowMs);
        return (
          <div key={day.dayKey} className="flex flex-col gap-2">
            <h3 className="text-caption font-medium text-muted">{dayLabel}</h3>
            <MeetingList label={`Meetings, ${dayLabel}`}>
              {day.meetings.map((meeting) => (
                <MeetingRow key={meeting.id} meeting={meeting} onOpen={onOpen} />
              ))}
            </MeetingList>
          </div>
        );
      })}
    </section>
  );
}

/** The live call, today's meetings and the week before, in that order. */
export function TodayScreen(): ReactNode {
  const navigation = useNavigation();
  const meetings = useMeetings("");
  const nowMs = useClockMs(DAY_LABEL_TICK_MS);
  const openMeeting = (meetingId: string) => {
    navigation.show(meetingView(meetingId));
  };
  const recentState = meetingListState(
    meetings,
    (pages) => recentMeetings(pages, nowMs),
    (recent) => recent.today.length === 0 && recent.earlierThisWeek.length === 0,
  );
  return (
    <div className="h-full overflow-y-auto px-6 py-5">
      <div className="flex flex-col gap-6">
        <header className="flex items-baseline gap-3">
          <h1 className="text-heading">Today</h1>
          <span className="text-body text-muted">{todayDate.format(new Date(nowMs))}</span>
        </header>
        <LiveCallRows />
        <AsyncView
          state={recentState}
          loadingLabel="Loading this week's meetings"
          empty={{
            title: "No meetings this week",
            children:
              "lifefs lists a meeting here a few minutes after its call ends. Older meetings are in the meetings list.",
            action: (
              <Button
                variant="ghost"
                onClick={() => {
                  navigation.show({ view: "meetings" });
                }}
              >
                Open all meetings
              </Button>
            ),
          }}
        >
          {(recent) => (
            <div className="flex flex-col gap-6">
              <TodayMeetings meetings={recent.today} onOpen={openMeeting} />
              <EarlierThisWeek
                meetings={recent.earlierThisWeek}
                nowMs={nowMs}
                onOpen={openMeeting}
              />
            </div>
          )}
        </AsyncView>
      </div>
    </div>
  );
}
