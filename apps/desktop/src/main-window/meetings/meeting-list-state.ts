import type { AsyncState } from "@lifefs/ui";
import { failureMessage } from "../../server/api";
import type { useMeetings } from "../client/queries";
import type { MeetingPage } from "../client/schema";

/**
 * The one view state of a meetings query. `asyncState` takes a plain query; this does the same
 * for the paged one, so each screen still renders exactly one of loading, empty, error, ready.
 */
export function meetingListState<Shown>(
  meetings: ReturnType<typeof useMeetings>,
  select: (pages: readonly MeetingPage[]) => Shown,
  isEmpty: (shown: Shown) => boolean,
): AsyncState<Shown> {
  switch (meetings.status) {
    case "pending":
      return { status: "loading" };
    case "error":
      return {
        status: "error",
        message: failureMessage(meetings.error),
        retry: () => void meetings.refetch(),
      };
    case "success": {
      const shown = select(meetings.data.pages);
      return isEmpty(shown) ? { status: "empty" } : { status: "ready", value: shown };
    }
  }
}
