import { Badge, Button, Confirm } from "@lifefs/ui";
import { type ReactNode, useState } from "react";
import { failureMessage } from "../../server/api";
import { useForgetVoice } from "../client/queries";
import type { Person } from "../client/schema";
import { DialogHold } from "../shell-holds";

type ForgetPrompt = "closed" | "asking";

function meetingCountLabel(meetingCount: number | null): string {
  // The people route does not count meetings yet; the row then shows the name alone.
  if (meetingCount === null) return "";
  return meetingCount === 1 ? "1 meeting" : `${String(meetingCount)} meetings`;
}

function ForgetVoice({ person }: { readonly person: Person }): ReactNode {
  const forgetVoice = useForgetVoice();
  const [prompt, setPrompt] = useState<ForgetPrompt>("closed");
  return (
    <>
      {forgetVoice.isError ? (
        <span role="alert" className="text-caption text-danger">
          {failureMessage(forgetVoice.error)}
        </span>
      ) : null}
      <Button
        size="sm"
        disabled={forgetVoice.isPending}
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
              forgetVoice.mutate(person.id);
            }}
          />
        </DialogHold>
      ) : null}
    </>
  );
}

function VoiceControl({ person }: { readonly person: Person }): ReactNode {
  switch (person.voice) {
    case "enrolled":
      return (
        <>
          <Badge tone="success">Voice enrolled</Badge>
          <ForgetVoice person={person} />
        </>
      );
    case "none":
      return <Badge tone="neutral">No voice</Badge>;
  }
}

/** One person: the name, the meetings they spoke in, and the voice enrolment. */
export function PersonRow({ person }: { readonly person: Person }): ReactNode {
  return (
    <li className="flex min-h-12 items-center justify-between gap-4 px-3 py-2.5">
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="truncate font-medium">{person.name}</span>
        <span className="text-caption text-muted tabular-nums">
          {meetingCountLabel(person.meeting_count)}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        <VoiceControl person={person} />
      </div>
    </li>
  );
}
