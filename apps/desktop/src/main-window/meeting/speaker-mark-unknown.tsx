// Marking a speaker as nobody to name. It forgets a voice stored from them, so the owner confirms.
import { Button, Confirm } from "@lifefs/ui";
import { IconUserQuestion } from "@tabler/icons-react";
import { type ReactNode, useState } from "react";
import { DialogHold } from "../shell-holds";

type MarkPrompt = "closed" | "confirming";

export function MarkUnknownControl({
  speakerTitle,
  isPending,
  onMark,
}: {
  readonly speakerTitle: string;
  readonly isPending: boolean;
  readonly onMark: () => void;
}): ReactNode {
  const [prompt, setPrompt] = useState<MarkPrompt>("closed");
  return (
    <>
      <Button
        size="sm"
        variant="ghost"
        isPending={isPending}
        onClick={() => {
          setPrompt("confirming");
        }}
      >
        <IconUserQuestion aria-hidden />
        Mark unknown
      </Button>
      {prompt === "confirming" ? (
        <DialogHold>
          <Confirm
            open
            onOpenChange={(isOpen) => {
              if (!isOpen) setPrompt("closed");
            }}
            title={`Mark ${speakerTitle} as unknown?`}
            description="lifefs stops naming this speaker and forgets any voice it stored from them. You can still assign a person later."
            action="Mark unknown"
            tone="danger"
            onConfirm={() => {
              onMark();
              setPrompt("closed");
            }}
          />
        </DialogHold>
      ) : null}
    </>
  );
}
