// The undo offer after a meeting is deleted. The shell holds the offer, because a delete from a
// meeting's page moves to Meetings, and the offer must still be there. Leaving Meetings drops it;
// the restore route still takes the meeting back for 30 days.
import { Button, Notice } from "@lifefs/ui";
import { createContext, type ReactNode, useContext } from "react";
import { failureMessage } from "../../server/api";
import { useRestoreMeeting } from "../client/queries";
import type { DeletedMeeting } from "../client/schema";
import type { UndoOffer } from "../shell-state";
import type { MainView } from "../view";
import { meetingTitle } from "./meeting-title";

export interface UndoDelete {
  readonly offer: UndoOffer;
  /** Shows Meetings with the offer for `meeting`, if the owner is still where they deleted it. */
  readonly meetingDeleted: (meeting: DeletedMeeting, deletedFrom: MainView) => void;
  readonly dropOffer: () => void;
}

export const UndoDeleteContext = createContext<UndoDelete | null>(null);

function useUndoDelete(): UndoDelete {
  const undo = useContext(UndoDeleteContext);
  if (undo === null) throw new Error("UndoDeleteContext: render inside the main window");
  return undo;
}

/** What a delete asked from `deletedFrom` hands on: the move to Meetings and the undo offer. */
export function useMeetingDeleted(deletedFrom: MainView): (meeting: DeletedMeeting) => void {
  const { meetingDeleted } = useUndoDelete();
  return (meeting) => {
    meetingDeleted(meeting, deletedFrom);
  };
}

/** The offer on the Meetings screen, until the owner restores, deletes another or leaves. */
export function UndoDeleteNotice(): ReactNode {
  const { offer, dropOffer } = useUndoDelete();
  switch (offer.step) {
    case "none":
      return null;
    case "offered":
      // Keyed, so a restore error from an earlier offer does not show under a new one.
      return <OfferedUndo key={offer.meeting.id} meeting={offer.meeting} onRestored={dropOffer} />;
  }
}

function OfferedUndo({
  meeting,
  onRestored,
}: {
  readonly meeting: DeletedMeeting;
  readonly onRestored: () => void;
}): ReactNode {
  const restore = useRestoreMeeting();
  return (
    <div className="flex flex-col gap-1">
      <Notice
        action={
          <Button
            size="sm"
            variant="tinted"
            disabled={restore.isPending}
            onClick={() => {
              restore.mutate(meeting.id, { onSuccess: onRestored });
            }}
          >
            {restore.isPending ? "Restoring…" : "Undo"}
          </Button>
        }
      >
        Deleted "{meetingTitle(meeting)}".
      </Notice>
      {restore.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(restore.error)}
        </p>
      ) : null}
    </div>
  );
}
