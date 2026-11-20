// The undo offer after a meeting is deleted. The shell holds the offer, because a delete from a
// meeting's page moves to Meetings, and the offer must still be there. Leaving Meetings drops it;
// the restore route still takes the meeting back for 30 days.
import { Button, Notice } from "@lifefs/ui";
import { createContext, type ReactNode, type RefObject, useContext, useRef } from "react";
import { failureMessage } from "../../server/api";
import { useRestoreMeeting } from "../client/queries";
import type { DeletedMeeting } from "../client/schema";
import { focusUnlessMoved, useFocusOnMount } from "../focus-on-mount";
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

/**
 * The offer on the Meetings screen, until the owner restores, deletes another or leaves. The offer
 * goes with its button once the meeting is back, so focus moves to `focusAfterRestore`.
 */
export function UndoDeleteNotice({
  deleteScope,
  focusAfterRestore,
}: {
  /** Where a delete starts on this screen; focus still there has not moved on. */
  readonly deleteScope: RefObject<HTMLElement | null>;
  readonly focusAfterRestore: RefObject<HTMLElement | null>;
}): ReactNode {
  const { offer, dropOffer } = useUndoDelete();
  switch (offer.step) {
    case "none":
      return null;
    case "offered":
      // Keyed, so a restore error from an earlier offer does not show under a new one.
      return (
        <OfferedUndo
          key={offer.meeting.id}
          meeting={offer.meeting}
          deleteScope={deleteScope}
          focusAfterRestore={focusAfterRestore}
          onRestored={dropOffer}
        />
      );
  }
}

function OfferedUndo({
  meeting,
  deleteScope,
  focusAfterRestore,
  onRestored,
}: {
  readonly meeting: DeletedMeeting;
  readonly deleteScope: RefObject<HTMLElement | null>;
  readonly focusAfterRestore: RefObject<HTMLElement | null>;
  readonly onRestored: () => void;
}): ReactNode {
  const restore = useRestoreMeeting();
  // The delete removed the control that had focus (the row's menu, or the whole page), so focus
  // moves to the one action that follows it. Its label says what was deleted, so the notice
  // itself is not a live region and is not read twice.
  const undoButton = useFocusOnMount<HTMLButtonElement>({ scope: deleteScope });
  const offer = useRef<HTMLDivElement>(null);
  const title = meetingTitle(meeting);
  return (
    <div ref={offer} className="flex flex-col gap-1">
      <Notice
        action={
          <Button
            ref={undoButton}
            size="sm"
            variant="tinted"
            aria-label={restore.isPending ? undefined : `Undo deleting "${title}"`}
            isPending={restore.isPending}
            onClick={() => {
              // The offer goes once the meeting is back. The restored meeting may sit outside the
              // current search, so focus goes to `focusAfterRestore`, not to its row.
              restore.mutate(meeting.id, {
                onSuccess: () => {
                  focusUnlessMoved(focusAfterRestore.current, offer.current);
                  onRestored();
                },
              });
            }}
          >
            {restore.isPending ? "Restoring…" : "Undo"}
          </Button>
        }
      >
        Deleted "{title}".
      </Notice>
      {restore.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(restore.error)}
        </p>
      ) : null}
    </div>
  );
}
