import { AsyncView, Button, Empty, Page, RowList, Section } from "@lifefs/ui";
import { type ReactNode, useCallback, useEffect, useMemo } from "react";
import { useDayClockMs } from "../../clock";
import { useOpenSettings } from "../../open-settings";
import { useShownTimes } from "../../shell/shown-zone";
import { useSetupChecklist } from "../../setup/query";
import type { ShownTimes } from "../../shown-times";
import { requiredSteps } from "../../setup/steps";
import { useMeetings } from "../client/queries";
import type { MeetingPage, MeetingSummary } from "../client/schema";
import { type AppCommand, useCommands } from "../commands";
import { meetingsByDay } from "../meetings/meeting-days";
import { meetingListState } from "../meetings/meeting-list-state";
import { MeetingRow } from "../meetings/meeting-row";
import { meetingView, useNavigation } from "../view";
import { LiveCallRows } from "./live-call-rows";

const EARLIER_DAY_COUNT = 6;

interface RecentMeetings {
  readonly today: readonly MeetingSummary[];
  readonly earlierThisWeek: readonly MeetingSummary[];
}

const dayKeyOf = (meeting: MeetingSummary, times: ShownTimes) =>
  times.dayKey(Date.parse(meeting.started_at));

/** The days Today shows: today and the six before it. */
function weekDayKeys(nowMs: number, times: ShownTimes): ReadonlySet<string> {
  return new Set([times.dayKey(nowMs), ...times.earlierDayKeys(nowMs, EARLIER_DAY_COUNT)]);
}

function recentMeetings(
  pages: readonly MeetingPage[],
  nowMs: number,
  times: ShownTimes,
): RecentMeetings {
  const loaded = pages.flatMap((page) => page.meetings);
  const todayKey = times.dayKey(nowMs);
  const earlierKeys = new Set(times.earlierDayKeys(nowMs, EARLIER_DAY_COUNT));
  return {
    today: loaded.filter((meeting) => dayKeyOf(meeting, times) === todayKey),
    earlierThisWeek: loaded.filter((meeting) => earlierKeys.has(dayKeyOf(meeting, times))),
  };
}

/**
 * Reads pages until one holds a meeting from before the week. The server sends newest first, so
 * after that meeting no page can add to Today.
 */
function useWeekOfMeetings(nowMs: number, times: ShownTimes) {
  const meetings = useMeetings("");
  const { data, hasNextPage, isFetchingNextPage, fetchNextPage } = meetings;
  useEffect(() => {
    if (data === undefined || !hasNextPage || isFetchingNextPage) return;
    const oldest = data.pages.at(-1)?.meetings.at(-1);
    if (oldest !== undefined && !weekDayKeys(nowMs, times).has(dayKeyOf(oldest, times))) return;
    void fetchNextPage();
  }, [data, hasNextPage, isFetchingNextPage, fetchNextPage, nowMs, times]);
  return meetings;
}

function MeetingRows({
  label,
  meetings,
  onOpen,
}: {
  readonly label: string;
  readonly meetings: readonly MeetingSummary[];
  readonly onOpen: (meetingId: string) => void;
}) {
  return (
    <RowList label={label}>
      {meetings.map((meeting) => (
        <MeetingRow key={meeting.id} meeting={meeting} onOpen={onOpen} />
      ))}
    </RowList>
  );
}

function TodayMeetings({
  meetings,
  onOpen,
}: {
  readonly meetings: readonly MeetingSummary[];
  readonly onOpen: (meetingId: string) => void;
}) {
  return (
    <Section title="Today">
      {meetings.length === 0 ? (
        <p className="text-body text-muted">
          No meetings yet today. A meeting appears here a few minutes after its call ends.
        </p>
      ) : (
        <MeetingRows label="Today's meetings" meetings={meetings} onOpen={onOpen} />
      )}
    </Section>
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
  const times = useShownTimes();
  if (meetings.length === 0) return null;
  return (
    <Section title="Earlier this week">
      {meetingsByDay(meetings, times).map((day) => {
        const firstMeeting = day.meetings[0];
        if (firstMeeting === undefined) return null;
        const dayLabel = times.dayLabel(firstMeeting.started_at, nowMs);
        return (
          <div key={day.dayKey} className="flex flex-col gap-2">
            <h3 className="text-caption font-medium text-muted">{dayLabel}</h3>
            <MeetingRows label={`Meetings, ${dayLabel}`} meetings={day.meetings} onOpen={onOpen} />
          </div>
        );
      })}
    </Section>
  );
}

/**
 * No meetings yet. While a required Setup step is open, the likely reason is that lifefs cannot
 * record yet, so the empty state sends the user to Setup. The checklist is read only here.
 */
function TodayEmpty({ openMeetings }: { readonly openMeetings: () => void }) {
  const setup = useSetupChecklist();
  const settings = useOpenSettings();
  const allMeetings = (
    <Button variant="ghost" onClick={openMeetings}>
      Open all meetings
    </Button>
  );
  if (setup.state === "read" && !setup.progress.isComplete) {
    const done = `${String(setup.progress.requiredDone)} of ${String(requiredSteps.length)} required steps are done.`;
    return (
      <Empty
        title="Finish setting up lifefs"
        action={
          <>
            <Button
              variant="primary"
              onClick={() => {
                settings.openPane("setup");
              }}
            >
              Open Setup
            </Button>
            {allMeetings}
          </>
        }
      >
        {done} A meeting appears here a few minutes after lifefs records its call.
        {settings.errorMessage === null ? null : (
          <span role="alert" className="mt-2 block text-danger">
            {settings.errorMessage}
          </span>
        )}
      </Empty>
    );
  }
  return (
    <Empty title="No meetings this week" action={allMeetings}>
      lifefs lists a meeting here a few minutes after its call ends. Older meetings are in the
      meetings list.
    </Empty>
  );
}

function useTodayCommands(openMeetings: () => void) {
  useCommands(
    useMemo(
      (): AppCommand[] => [
        {
          id: "today.all_meetings",
          title: "Open all meetings",
          group: "today",
          keywords: ["older", "list", "history"],
          commandKey: null,
          run: openMeetings,
        },
      ],
      [openMeetings],
    ),
  );
}

/** The live call, today's meetings and the week before, in that order. */
export function TodayScreen(): ReactNode {
  const navigation = useNavigation();
  const nowMs = useDayClockMs();
  const times = useShownTimes();
  const meetings = useWeekOfMeetings(nowMs, times);
  const { show } = navigation;
  const openMeetings = useCallback(() => {
    show({ view: "meetings" });
  }, [show]);
  useTodayCommands(openMeetings);
  const openMeeting = (meetingId: string) => {
    show(meetingView(meetingId));
  };
  const recentState = meetingListState(
    meetings,
    (pages) => recentMeetings(pages, nowMs, times),
    (recent) => recent.today.length === 0 && recent.earlierThisWeek.length === 0,
  );
  return (
    <Page title="Today" aside={times.longDay(nowMs)}>
      <LiveCallRows />
      {recentState.status === "empty" ? (
        <TodayEmpty openMeetings={openMeetings} />
      ) : (
        <AsyncView state={recentState} loadingLabel="Loading this week's meetings">
          {(recent) => (
            <div className="flex flex-col gap-8">
              <TodayMeetings meetings={recent.today} onOpen={openMeeting} />
              <EarlierThisWeek
                meetings={recent.earlierThisWeek}
                nowMs={nowMs}
                onOpen={openMeeting}
              />
            </div>
          )}
        </AsyncView>
      )}
    </Page>
  );
}
