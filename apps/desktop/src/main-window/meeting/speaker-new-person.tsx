import { Button, Dialog, Field, Input } from "@lifefs/ui";
import { IconUserPlus } from "@tabler/icons-react";
import { type ReactNode, useId, useState } from "react";
import { failureMessage } from "../../server/api";
import { useCreatePerson } from "../client/queries";
import { DialogHold } from "../shell-holds";

type Prompt = "closed" | "naming";

function NameForm({
  formId,
  draft,
  failure,
  onDraft,
  onSubmit,
}: {
  readonly formId: string;
  readonly draft: string;
  readonly failure: string | null;
  readonly onDraft: (draft: string) => void;
  readonly onSubmit: () => void;
}) {
  return (
    <form
      id={formId}
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit();
      }}
    >
      <Field label="Full name" {...(failure === null ? {} : { error: failure })}>
        {(control) => (
          <Input
            {...control}
            value={draft}
            autoComplete="off"
            onChange={(event) => {
              onDraft(event.target.value);
            }}
          />
        )}
      </Field>
    </form>
  );
}

/** The open dialog. It mounts on open, so each opening starts with an empty name and no error. */
function NameDialog({
  speakerTitle,
  onClose,
  onCreated,
}: {
  readonly speakerTitle: string;
  readonly onClose: () => void;
  readonly onCreated: (personId: string) => void;
}) {
  const createPerson = useCreatePerson();
  const [draft, setDraft] = useState("");
  const formId = useId();
  const name = draft.trim();
  return (
    <Dialog
      open
      onOpenChange={(isOpen) => {
        if (!isOpen) onClose();
      }}
      title={`Name ${speakerTitle} as a new person`}
      description="lifefs adds the person to People and assigns this speaker to them."
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={formId}
            variant="primary"
            disabled={name === ""}
            isPending={createPerson.isPending}
          >
            Add and assign
          </Button>
        </>
      }
    >
      <NameForm
        formId={formId}
        draft={draft}
        failure={createPerson.isError ? failureMessage(createPerson.error) : null}
        onDraft={setDraft}
        onSubmit={() => {
          if (name === "" || createPerson.isPending) return;
          createPerson.mutate(name, {
            onSuccess: (person) => {
              onClose();
              onCreated(person.id);
            },
          });
        }}
      />
    </Dialog>
  );
}

/** Adds a person from the speakers panel and hands back their id, so the speaker is named at once. */
export function NewPersonForSpeaker({
  speakerTitle,
  onCreated,
}: {
  readonly speakerTitle: string;
  readonly onCreated: (personId: string) => void;
}): ReactNode {
  const [prompt, setPrompt] = useState<Prompt>("closed");
  return (
    <>
      <Button
        size="sm"
        variant="ghost"
        onClick={() => {
          setPrompt("naming");
        }}
      >
        <IconUserPlus aria-hidden />
        New person
      </Button>
      {prompt === "naming" ? (
        <DialogHold>
          <NameDialog
            speakerTitle={speakerTitle}
            onClose={() => {
              setPrompt("closed");
            }}
            onCreated={onCreated}
          />
        </DialogHold>
      ) : null}
    </>
  );
}
