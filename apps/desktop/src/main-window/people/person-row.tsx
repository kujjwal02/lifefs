import { Badge, Button, Confirm } from "@lifefs/ui";
import { type ReactNode, useRef, useState } from "react";
import { failureMessage } from "../../server/api";
import { useForgetVoice } from "../client/queries";
import type { Person } from "../client/schema";
import { DialogHold } from "../shell-holds";
import { focusUnlessMoved } from "../focus-on-mount";

type ForgetPrompt = "closed" | "asking";

function meetingCountLabel(meetingCount: number | null): string {
  // The people route does not count meetings yet; the row then shows the name alone.
  if (meetingCount === null) return "";
  return meetingCount === 1 ? "1 meeting" : `${String(meetingCount)} meetings`;
}

/** Asks before the stored voice goes. The row owns the request, because this button goes with it. */
function ForgetVoice({
  person,
  isForgetting,
  onForget,
}: {
  readonly person: Person;
  readonly isForgetting: boolean;
  readonly onForget: () => void;
}): ReactNode {
  const [prompt, setPrompt] = useState<ForgetPrompt>("closed");
  return (
    <>
      <Button
        size="sm"
        isPending={isForgetting}
        onClick={() => {
          setPrompt("asking");
        }}
      >
        Forget voice
      </Button>
      {prompt === "asking" ? (
        <DialogHold>
          <Confirm
            open
            onOpenChange={(open) => {
              setPrompt(open ? "asking" : "closed");
            }}
            title={`Forget the voice of ${person.name}?`}
            description="lifefs deletes the stored voice and stops naming this person in new meetings. Names in past meetings stay. To enrol the voice again, assign a speaker with Remember voice."
            action="Forget voice"
            tone="danger"
            onConfirm={() => {
              setPrompt("closed");
              onForget();
            }}
          />
        </DialogHold>
      ) : null}
    </>
  );
}

function VoiceControl({
  person,
  isForgetting,
  onForget,
}: {
  readonly person: Person;
  readonly isForgetting: boolean;
  readonly onForget: () => void;
}): ReactNode {
  switch (person.voice) {
    case "enrolled":
      return (
        <>
          <Badge tone="success">Voice enrolled</Badge>
          <ForgetVoice person={person} isForgetting={isForgetting} onForget={onForget} />
        </>
      );
    case "none":
      return <Badge tone="neutral">No voice</Badge>;
  }
}

/** One person: the name, the meetings they spoke in, and the voice enrolment. */
export function PersonRow({ person }: { readonly person: Person }): ReactNode {
  // The row owns the request: a request's own callbacks fire only while its owner is mounted,
  // and the row outlives the Forget voice button.
  const forgetVoice = useForgetVoice();
  const name = useRef<HTMLSpanElement>(null);
  const row = useRef<HTMLLIElement>(null);
  return (
    <li ref={row} className="flex min-h-12 items-center justify-between gap-4 px-3 py-2.5">
      <div className="flex min-w-0 flex-col gap-0.5">
        <span ref={name} tabIndex={-1} className="truncate font-medium">
          {person.name}
        </span>
        <span className="text-caption text-muted tabular-nums">
          {meetingCountLabel(person.meeting_count)}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {forgetVoice.isError ? (
          <span role="alert" className="text-caption text-danger">
            {failureMessage(forgetVoice.error)}
          </span>
        ) : null}
        <VoiceControl
          person={person}
          isForgetting={forgetVoice.isPending}
          onForget={() => {
            // The voice goes, and the button with it, so focus moves to the person's name.
            forgetVoice.mutate(person.id, {
              onSuccess: () => {
                focusUnlessMoved(name.current, row.current);
              },
            });
          }}
        />
      </div>
    </li>
  );
}
