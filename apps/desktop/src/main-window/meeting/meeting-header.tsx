import { IconButton, Menu } from "@lifefs/ui";
import { IconArrowLeft, IconDots, IconFileExport, IconTrash } from "@tabler/icons-react";
import type { UseMutationResult } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { useShownTimes } from "../../shell/shown-zone";
import { failureMessage } from "../../server/api";
import { useDeleteMeeting } from "../client/queries";
import type { ExportedNote, MeetingDetail } from "../client/schema";
import { useMeetingDeleted } from "../meetings/undo-delete";
import { closedPrompt, DeleteMeetingConfirm, type DeletePrompt } from "../meetings/delete-meeting";
import { meetingTitle } from "../meetings/meeting-title";
import { useNavigation } from "../view";
import { NowPlaying } from "./now-playing";
import type { Playback } from "./playback";

type ExportMutation = UseMutationResult<ExportedNote, Error, string>;

/** Whether the header shows the now-playing pill. The screen decides from run and tab. */
export type NowPlayingVisibility = "shown" | "hidden";

/** The export's outcome under the title: a path when it worked, an alert when it did not. */
function ExportOutcome({ exported }: { readonly exported: ExportMutation }): ReactNode {
  switch (exported.status) {
    case "idle":
      return null;
    case "pending":
      return <p className="text-caption text-muted">Exporting the note…</p>;
    case "success":
      return (
        <p className="text-caption text-muted">
          Exported to <span className="font-mono select-text">{exported.data.path}</span>
        </p>
      );
    case "error":
      return (
        <p role="alert" className="text-caption text-danger">
          The note was not exported. {failureMessage(exported.error)}
        </p>
      );
  }
}

/** Whole minutes from start to end, or nothing while the end is unknown. */
function durationLabel(meeting: MeetingDetail): string | null {
  if (meeting.ended_at === null) return null;
  const spanMs = Date.parse(meeting.ended_at) - Date.parse(meeting.started_at);
  if (!Number.isFinite(spanMs) || spanMs < 0) return null;
  return `${String(Math.round(spanMs / 60_000))} min`;
}

function peopleLabel(count: number): string {
  return count === 1 ? "1 person" : `${String(count)} people`;
}

/** When, how long and how many, on one line; the names sit in the people count's title. */
function MeetingFacts({ meeting }: { readonly meeting: MeetingDetail }) {
  const times = useShownTimes();
  const duration = durationLabel(meeting);
  const attendeeCount = meeting.attendees.length;
  return (
    <p className="truncate text-caption text-muted">
      {times.stamp(meeting.started_at)}
      {duration === null ? null : ` · ${duration}`}
      {attendeeCount === 0 ? null : (
        <>
          {" · "}
          <span title={meeting.attendees.join(", ")}>{peopleLabel(attendeeCount)}</span>
        </>
      )}
    </p>
  );
}

function HeaderMenu({
  onExport,
  onDelete,
}: {
  readonly onExport: () => void;
  readonly onDelete: () => void;
}) {
  return (
    <Menu
      trigger={<IconButton label="Meeting actions" icon={<IconDots />} size="sm" variant="quiet" />}
      entries={[
        { kind: "action", label: "Export note", icon: <IconFileExport />, onSelect: onExport },
        {
          kind: "action",
          label: "Delete meeting",
          icon: <IconTrash />,
          tone: "danger",
          onSelect: onDelete,
        },
      ]}
    />
  );
}

function PillSlot({
  nowPlaying,
  playback,
  onOpenTranscript,
}: {
  readonly nowPlaying: NowPlayingVisibility;
  readonly playback: Playback;
  readonly onOpenTranscript: () => void;
}): ReactNode {
  switch (nowPlaying) {
    case "shown":
      return <NowPlaying playback={playback} onOpenTranscript={onOpenTranscript} />;
    case "hidden":
      return null;
  }
}

function BackToMeetings() {
  const navigation = useNavigation();
  return (
    <IconButton
      label="Back to meetings"
      icon={<IconArrowLeft />}
      size="sm"
      variant="quiet"
      onClick={() => {
        navigation.show({ view: "meetings" });
      }}
    />
  );
}

/** The meeting's title and facts, the now-playing pill, its actions, and their outcomes. */
export function MeetingHeader({
  meeting,
  exported,
  onExport,
  playback,
  nowPlaying,
  onOpenTranscript,
}: {
  readonly meeting: MeetingDetail;
  readonly exported: ExportMutation;
  readonly onExport: () => void;
  readonly playback: Playback;
  readonly nowPlaying: NowPlayingVisibility;
  readonly onOpenTranscript: () => void;
}) {
  const remove = useDeleteMeeting(useMeetingDeleted(useNavigation().current));
  const [prompt, setPrompt] = useState<DeletePrompt>(closedPrompt);
  return (
    <header className="flex flex-col gap-0.5">
      <div className="flex min-w-0 items-center gap-2">
        <BackToMeetings />
        <h1 className="min-w-0 flex-1 truncate text-heading">{meetingTitle(meeting)}</h1>
        <PillSlot nowPlaying={nowPlaying} playback={playback} onOpenTranscript={onOpenTranscript} />
        <HeaderMenu
          onExport={onExport}
          onDelete={() => {
            setPrompt({ step: "confirming", meeting });
          }}
        />
      </div>
      {/* Indented past the back button so the facts line up under the title. */}
      <div className="pl-9">
        <MeetingFacts meeting={meeting} />
      </div>
      <ExportOutcome exported={exported} />
      {remove.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(remove.error)}
        </p>
      ) : null}
      <DeleteMeetingConfirm
        prompt={prompt}
        onClose={() => {
          setPrompt(closedPrompt);
        }}
        onConfirm={(deleted) => {
          remove.mutate(deleted);
        }}
      />
    </header>
  );
}
