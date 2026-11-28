// The meeting list: rows grouped by day in the shown zone, each with its menu, read a page at a time.
import { AsyncView, Button, IconButton, Menu, RowList } from "@lifefs/ui";
import { IconDots, IconTrash } from "@tabler/icons-react";
import { useEffect, useRef } from "react";
import { useDayClockMs } from "../../clock";
import { useShownTimes } from "../../shell/shown-zone";
import { useMeetings } from "../client/queries";
import type { MeetingSummary } from "../client/schema";
import { focusUnlessMoved } from "../focus-on-mount";
import { meetingView, useNavigation } from "../view";
import { meetingsByDay } from "./meeting-days";
import { meetingListState } from "./meeting-list-state";
import { MeetingRow } from "./meeting-row";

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
  const nowMs = useDayClockMs();
  const times = useShownTimes();
  return (
    <div className="flex flex-col gap-5">
      {meetingsByDay(meetings, times).map((day) => {
        const firstMeeting = day.meetings[0];
        if (firstMeeting === undefined) return null;
        const dayLabel = times.dayLabel(firstMeeting.started_at, nowMs);
        return (
          <section key={day.dayKey} className="flex flex-col gap-2">
            <h2 className="text-caption font-medium text-muted">{dayLabel}</h2>
            <RowList label={`Meetings, ${dayLabel}`}>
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
            </RowList>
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
    <Button variant="ghost" className="self-start" isPending={isLoading} onClick={onLoad}>
      {isLoading ? "Loading…" : "Load more"}
    </Button>
  );
}

/** Where focus lands after Load more: nowhere to move, or the first row of the page it asked for. */
type Landing = { readonly kind: "stay" } | { readonly kind: "row"; readonly index: number };

const stay: Landing = { kind: "stay" };

/**
 * Keeps focus when Load more goes away. While pages remain, the button stays and keeps focus,
 * so the next press loads again. The last page removes it, so focus moves to that page's first
 * meeting, where reading goes on, rather than falling to the page.
 */
function useLoadMoreLanding(isFetching: boolean, hasNextPage: boolean) {
  const list = useRef<HTMLDivElement>(null);
  // A ref, not state: the landing changes no render, only where focus goes once the page lands.
  const landing = useRef<Landing>(stay);
  useEffect(() => {
    const pending = landing.current;
    if (pending.kind === "stay" || isFetching) return;
    if (!hasNextPage) {
      // A row's first button opens the meeting; its menu trigger follows it.
      const rows = list.current?.querySelectorAll<HTMLElement>("li > button:first-child") ?? [];
      focusUnlessMoved(rows[pending.index] ?? null);
    }
    landing.current = stay;
  }, [isFetching, hasNextPage]);
  return {
    list,
    /** Call before the load, with the number of meetings shown now. */
    landAfter: (shownCount: number) => {
      landing.current = { kind: "row", index: shownCount };
    },
  };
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
  const { list, landAfter } = useLoadMoreLanding(meetings.isFetchingNextPage, meetings.hasNextPage);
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
          <div ref={list} className="contents">
            <MeetingDays
              meetings={shownMeetings}
              onOpen={(meetingId) => {
                navigation.show(meetingView(meetingId));
              }}
              onDelete={onDelete}
            />
          </div>
        )}
      </AsyncView>
      {meetings.hasNextPage ? (
        <LoadMore
          isLoading={meetings.isFetchingNextPage}
          onLoad={() => {
            landAfter(
              meetings.data?.pages.reduce((count, page) => count + page.meetings.length, 0) ?? 0,
            );
            void meetings.fetchNextPage();
          }}
        />
      ) : null}
    </>
  );
}
