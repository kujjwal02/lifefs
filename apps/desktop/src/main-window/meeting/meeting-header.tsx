import { Button } from "@lifefs/ui";
import { IconArrowLeft, IconFileExport, IconTrash } from "@tabler/icons-react";
import type { UseMutationResult } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { istStamp } from "../../format";
import { failureMessage } from "../../server/api";
import { useDeleteMeeting } from "../client/queries";
import type { ExportedNote, MeetingDetail } from "../client/schema";
import { useOfferUndo } from "../meetings/undo-delete";
import { closedPrompt, DeleteMeetingConfirm, type DeletePrompt } from "../meetings/delete-meeting";
import { meetingTitle } from "../meetings/meeting-title";
import { useNavigation } from "../view";

type ExportMutation = UseMutationResult<ExportedNote, Error, string>;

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

function HeaderActions({
  onExport,
  onDelete,
}: {
  readonly onExport: () => void;
  readonly onDelete: () => void;
}) {
  const navigation = useNavigation();
  return (
    <div className="flex items-start gap-2">
      <Button
        size="sm"
        variant="ghost"
        onClick={() => {
          navigation.show({ view: "meetings" });
        }}
      >
        <IconArrowLeft aria-hidden />
        Meetings
      </Button>
      <div className="flex-1" />
      <Button size="sm" variant="tinted" onClick={onExport}>
        <IconFileExport aria-hidden />
        Export note
      </Button>
      <Button size="sm" variant="tinted" onClick={onDelete}>
        <IconTrash aria-hidden />
        Delete
      </Button>
    </div>
  );
}

/** The meeting's title, time and people, its actions, and their outcomes. */
export function MeetingHeader({
  meeting,
  exported,
  onExport,
}: {
  readonly meeting: MeetingDetail;
  readonly exported: ExportMutation;
  readonly onExport: () => void;
}) {
  const navigation = useNavigation();
  const remove = useDeleteMeeting();
  const offerUndo = useOfferUndo();
  const [prompt, setPrompt] = useState<DeletePrompt>(closedPrompt);
  return (
    <header className="flex flex-col gap-1">
      <HeaderActions
        onExport={onExport}
        onDelete={() => {
          setPrompt({ step: "confirming", meeting });
        }}
      />
      <h1 className="text-heading">{meetingTitle(meeting)}</h1>
      <p className="text-caption text-muted">
        {istStamp(meeting.started_at)}
        {meeting.attendees.length === 0 ? "" : ` · ${meeting.attendees.join(", ")}`}
      </p>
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
          remove.mutate(deleted, {
            onSuccess: () => {
              offerUndo(deleted);
              navigation.show({ view: "meetings" });
            },
          });
        }}
      />
    </header>
  );
}
