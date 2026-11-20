// The one delete dialog for a meeting, from its row menu or its page.
import { Confirm } from "@lifefs/ui";
import { DialogHold } from "../shell-holds";
import type { MeetingSummary } from "../client/schema";
import { meetingTitle } from "./meeting-title";

/** The dialog holds the meeting it asks about, so no row can be deleted by a stale id. */
export type DeletePrompt =
  | { readonly step: "closed" }
  | { readonly step: "confirming"; readonly meeting: Pick<MeetingSummary, "id" | "title"> };

export const closedPrompt: DeletePrompt = { step: "closed" };

export function DeleteMeetingConfirm({
  prompt,
  onClose,
  onConfirm,
}: {
  readonly prompt: DeletePrompt;
  readonly onClose: () => void;
  readonly onConfirm: (meetingId: string) => void;
}) {
  switch (prompt.step) {
    case "closed":
      return null;
    case "confirming":
      return (
        <DialogHold>
          <Confirm
            open
            onOpenChange={(isOpen) => {
              if (!isOpen) onClose();
            }}
            title={`Delete "${meetingTitle(prompt.meeting)}"?`}
            description="lifefs removes the meeting, its transcript and its note. The recording files on this Mac and the stored observations stay."
            action="Delete meeting"
            tone="danger"
            onConfirm={() => {
              onConfirm(prompt.meeting.id);
              onClose();
            }}
          />
        </DialogHold>
      );
  }
}
