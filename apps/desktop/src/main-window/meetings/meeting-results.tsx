// The meeting list: rows grouped by IST day, each with its menu, read a page at a time.
import { AsyncView, Button, IconButton, Menu } from "@lifefs/ui";
import { IconDots, IconTrash } from "@tabler/icons-react";
import { useClockMs } from "../../clock";
import { useMeetings } from "../client/queries";
import type { MeetingSummary } from "../client/schema";
import { meetingView, useNavigation } from "../view";
import { DAY_LABEL_TICK_MS, istDayLabel, meetingsByDay } from "./ist-day";
import { meetingListState } from "./meeting-list-state";
import { MeetingList, MeetingRow } from "./meeting-row";

function RowMenu({ onDelete }: { readonly onDelete: () => void }) {
  return (
    <Menu
      trigger={<IconButton label="Meeting actions" icon={<IconDots />} size="sm" variant="quiet" />}
      entries={[
        {
          kind: "action",
          label: "Delete meeting",
          icon: <IconTrash size={16} aria-hidden />,
          tone: "danger",
          onSelect: onDelete,
        },
      ]}
    />
  );
}

function MeetingDays({
  meetings,
  onOpen,
  onDelete,
}: {
  readonly meetings: readonly MeetingSummary[];
  readonly onOpen: (meetingId: string) => void;
  readonly onDelete: (meeting: MeetingSummary) => void;
}) {
  const nowMs = useClockMs(DAY_LABEL_TICK_MS);
  return (
    <div className="flex flex-col gap-5">
      {meetingsByDay(meetings).map((day) => {
        const firstMeeting = day.meetings[0];
        if (firstMeeting === undefined) return null;
        const dayLabel = istDayLabel(firstMeeting.started_at, nowMs);
        return (
          <section key={day.dayKey} className="flex flex-col gap-2">
            <h2 className="text-caption font-medium text-muted">{dayLabel}</h2>
            <MeetingList label={`Meetings, ${dayLabel}`}>
              {day.meetings.map((meeting) => (
                <MeetingRow
                  key={meeting.id}
                  meeting={meeting}
                  onOpen={onOpen}
                  trailing={
                    <RowMenu
                      onDelete={() => {
                        onDelete(meeting);
                      }}
                    />
                  }
                />
              ))}
            </MeetingList>
          </section>
        );
      })}
    </div>
  );
}

/** What the list says when it is empty: nothing recorded yet, or nothing matches the search. */
function emptyMeetings(query: string, onClearSearch: () => void) {
  if (query === "") {
    return {
      title: "No meetings yet",
      children: "A meeting appears here a few minutes after its call ends.",
    };
  }
  return {
    title: "No meeting matches",
    children: "Try fewer words, or clear the search to see every meeting.",
    action: (
      <Button variant="ghost" onClick={onClearSearch}>
        Clear search
      </Button>
    ),
  };
}

function LoadMore({
  isLoading,
  onLoad,
}: {
  readonly isLoading: boolean;
  readonly onLoad: () => void;
}) {
  return (
    <Button variant="ghost" className="self-start" disabled={isLoading} onClick={onLoad}>
      {isLoading ? "Loading…" : "Load more"}
    </Button>
  );
}

/** The meetings that match the settled search, read a page at a time. */
export function MeetingResults({
  query,
  onClearSearch,
  onDelete,
}: {
  readonly query: string;
  readonly onClearSearch: () => void;
  readonly onDelete: (meeting: MeetingSummary) => void;
}) {
  const meetings = useMeetings(query);
  const navigation = useNavigation();
  const listState = meetingListState(
    meetings,
    (pages) => pages.flatMap((page) => page.meetings),
    (shown) => shown.length === 0,
  );
  return (
    <>
      <AsyncView
        state={listState}
        loadingLabel="Loading meetings"
        empty={emptyMeetings(query, onClearSearch)}
      >
        {(shownMeetings) => (
          <MeetingDays
            meetings={shownMeetings}
            onOpen={(meetingId) => {
              navigation.show(meetingView(meetingId));
            }}
            onDelete={onDelete}
          />
        )}
      </AsyncView>
      {meetings.hasNextPage ? (
        <LoadMore
          isLoading={meetings.isFetchingNextPage}
          onLoad={() => {
            void meetings.fetchNextPage();
          }}
        />
      ) : null}
    </>
  );
}
