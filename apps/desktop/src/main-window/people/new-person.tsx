import { Button, Field, Input } from "@lifefs/ui";
import { IconPlus } from "@tabler/icons-react";
import { type ReactNode, type RefObject, useState } from "react";
import { failureMessage } from "../../server/api";
import { useCreatePerson } from "../client/queries";

/** Adds a person by name, so a speaker can be assigned to them later. */
export function NewPerson({
  nameInput,
}: {
  readonly nameInput: RefObject<HTMLInputElement | null>;
}): ReactNode {
  const createPerson = useCreatePerson();
  const [draftName, setDraftName] = useState("");
  const name = draftName.trim();
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name === "" || createPerson.isPending) return;
        createPerson.mutate(name, {
          onSuccess: () => {
            setDraftName("");
          },
        });
      }}
    >
      <Field
        label="New person"
        hint="Voice enrolment starts when you assign a speaker to this person with Remember voice."
        {...(createPerson.isError ? { error: failureMessage(createPerson.error) } : {})}
      >
        {(control) => (
          <div className="flex items-center gap-2">
            <Input
              {...control}
              ref={nameInput}
              value={draftName}
              placeholder="Full name"
              autoComplete="off"
              onChange={(event) => {
                setDraftName(event.target.value);
              }}
              className="max-w-field flex-1"
            />
            <Button type="submit" disabled={name === "" || createPerson.isPending}>
              <IconPlus aria-hidden />
              Add person
            </Button>
          </div>
        )}
      </Field>
    </form>
  );
}
