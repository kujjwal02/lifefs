// The undo offer after a meeting is deleted. It lives above the screens, because a delete from a
// meeting's page moves to Meetings, and the offer must still be there. Leaving Meetings drops it;
// the restore route still takes the meeting back for 30 days.
import { Button, Notice } from "@lifefs/ui";
import {
  createContext,
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { failureMessage } from "../../server/api";
import { useRestoreMeeting } from "../client/queries";
import type { DeletedMeeting } from "../client/schema";
import type { MainView } from "../view";
import { meetingTitle } from "./meeting-title";

type UndoOffer =
  | { readonly step: "none" }
  | { readonly step: "offered"; readonly meeting: DeletedMeeting };

interface UndoDelete {
  readonly offer: UndoOffer;
  readonly offerUndo: (meeting: DeletedMeeting) => void;
  readonly dropOffer: () => void;
}

const UndoDeleteContext = createContext<UndoDelete | null>(null);

function useUndoDelete(): UndoDelete {
  const undo = useContext(UndoDeleteContext);
  if (undo === null) throw new Error("UndoDeleteContext: render inside the main window");
  return undo;
}

/** Holds the offer. `shownView` is the shell's view name: leaving Meetings drops the offer. */
export function UndoDeleteProvider({
  shownView,
  children,
}: {
  readonly shownView: MainView["view"];
  readonly children: ReactNode;
}): ReactNode {
  const [offer, setOffer] = useState<UndoOffer>({ step: "none" });
  const lastView = useRef(shownView);
  useEffect(() => {
    if (lastView.current === "meetings" && shownView !== "meetings") setOffer({ step: "none" });
    lastView.current = shownView;
  }, [shownView]);
  const undo = useMemo(
    (): UndoDelete => ({
      offer,
      offerUndo: (meeting) => {
        setOffer({ step: "offered", meeting });
      },
      dropOffer: () => {
        setOffer({ step: "none" });
      },
    }),
    [offer],
  );
  return <UndoDeleteContext value={undo}>{children}</UndoDeleteContext>;
}

/** Hands a deleted meeting to the undo offer. */
export function useOfferUndo(): (meeting: DeletedMeeting) => void {
  return useUndoDelete().offerUndo;
}

/** The offer on the Meetings screen, until the owner restores or leaves the screen. */
export function UndoDeleteNotice(): ReactNode {
  const { offer, dropOffer } = useUndoDelete();
  const restore = useRestoreMeeting();
  switch (offer.step) {
    case "none":
      return null;
    case "offered": {
      const { meeting } = offer;
      return (
        <div className="flex flex-col gap-1">
          <Notice
            action={
              <Button
                size="sm"
                variant="tinted"
                disabled={restore.isPending}
                onClick={() => {
                  restore.mutate(meeting.id, { onSuccess: dropOffer });
                }}
              >
                {restore.isPending ? "Restoring…" : "Undo"}
              </Button>
            }
          >
            Deleted "{meetingTitle(meeting)}". You can undo this for 30 days.
          </Notice>
          {restore.isError ? (
            <p role="alert" className="text-caption text-danger">
              {failureMessage(restore.error)}
            </p>
          ) : null}
        </div>
      );
    }
  }
}
