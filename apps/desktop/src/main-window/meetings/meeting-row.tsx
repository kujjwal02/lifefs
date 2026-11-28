import { Badge } from "@lifefs/ui";
import type { ReactNode } from "react";
import type { MediaState, MeetingSummary } from "../client/schema";
import { useShownTimes } from "../../shell/shown-zone";
import { meetingTimeRange } from "./meeting-days";
import { meetingTitle } from "./meeting-title";

const SHOWN_ATTENDEE_COUNT = 3;

/** What the recording of a meeting is, in one word. A meeting with no recording shows nothing. */
function MediaBadge({ media }: { readonly media: MediaState }): ReactNode {
  switch (media) {
    case "none":
      return null;
    case "stems":
      return <Badge tone="neutral">Raw recording</Badge>;
    case "finalizing":
      return <Badge tone="working">Finalizing</Badge>;
    case "finalized":
      return <Badge tone="success">Recording</Badge>;
    case "archived":
      return <Badge tone="info">Archived</Badge>;
    case "purge_due":
      return <Badge tone="info">Leaving this Mac</Badge>;
    case "purge_kept":
      return <Badge tone="warning">Kept on this Mac</Badge>;
    case "purged":
      return <Badge tone="neutral">Media purged</Badge>;
    case "video_purge_due":
      return <Badge tone="info">Video leaving this Mac</Badge>;
    case "video_purge_kept":
      return <Badge tone="warning">Video kept on this Mac</Badge>;
    case "video_purged":
      return <Badge tone="neutral">Video deleted</Badge>;
    case "finalize_failed":
      return <Badge tone="danger">Finalize failed</Badge>;
    case "imported_on_mac":
      return <Badge tone="success">Recording</Badge>;
    case "imported_on_drive":
      return <Badge tone="info">On Drive</Badge>;
  }
}

function attendeeLine(attendees: readonly string[]): string | null {
  if (attendees.length === 0) return null;
  const shown = attendees.slice(0, SHOWN_ATTENDEE_COUNT).join(", ");
  const hiddenCount = attendees.length - SHOWN_ATTENDEE_COUNT;
  return hiddenCount > 0 ? `${shown} and ${String(hiddenCount)} more` : shown;
}

/**
 * One meeting in a list. The row opens the meeting; `trailing` holds controls that must not sit
 * inside the row's button, such as the row menu.
 */
export function MeetingRow({
  meeting,
  onOpen,
  trailing,
}: {
  readonly meeting: MeetingSummary;
  readonly onOpen: (meetingId: string) => void;
  readonly trailing?: ReactNode;
}) {
  const times = useShownTimes();
  const attendees = attendeeLine(meeting.attendees);
  return (
    <li className="flex items-center gap-2 pr-2 transition-colors duration-(--duration-press) hover:bg-tint">
      <button
        type="button"
        onClick={() => {
          onOpen(meeting.id);
        }}
        className="flex min-h-12 min-w-0 flex-1 items-center gap-3 rounded-sm px-3 py-2 text-left"
      >
        <span className="w-11 shrink-0 text-caption text-muted tabular-nums">
          {times.hourMinute(meeting.started_at)}
        </span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="truncate text-body font-medium text-ink">{meetingTitle(meeting)}</span>
          <span className="truncate text-caption text-muted">
            {meetingTimeRange(meeting, times)}
            {attendees === null ? null : ` · ${attendees}`}
          </span>
        </span>
        <MediaBadge media={meeting.media} />
      </button>
      {trailing}
    </li>
  );
}
