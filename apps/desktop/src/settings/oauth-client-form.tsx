// The Google OAuth client (decision 109): the owner pastes the id and secret of a Desktop app
// client from their own Google Cloud project, once. No sign-in starts without it.
import { Button, Confirm, Field, Input } from "@lifefs/ui";
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { type RefObject, type SyntheticEvent, useRef, useState } from "react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useSetOauthClient } from "../server/google-queries";
import type { OAuthClient, OAuthClientChange } from "../server/schema";
import { ClientFileButton } from "./oauth-client-file";
import { oauthClientStatus } from "./row-status";
import { SettingError } from "./rows";
import { StatusBadge } from "./status-badge";

/**
 * Every Google OAuth client id ends with this. The server holds the same rule and is the
 * authority; this copy only spares a round trip for a wrong paste.
 */
const CLIENT_ID_SUFFIX = ".apps.googleusercontent.com";

function inputText(input: HTMLInputElement | null): string {
  return input?.value.trim() ?? "";
}

/** The steps the docs guide "Create the Google OAuth client" gives in full. */
function GuideSteps() {
  const open = useMutation({
    mutationFn: () => (isTauri() ? commands.openGoogleCloudCredentials() : Promise.resolve(null)),
  });
  return (
    <div className="flex flex-col gap-2">
      <ol className="flex list-decimal flex-col gap-1 pl-5 text-caption text-pretty text-muted">
        <li>In Google Cloud, create a project and turn on the Google Calendar and Drive APIs.</li>
        <li>Set up the consent screen and publish it, so sign-ins do not expire after 7 days.</li>
        <li>
          Create an OAuth client of type Desktop app. Download its JSON file and load it below, or
          paste its ID and secret.
        </li>
      </ol>
      <p className="text-caption text-muted">
        The lifefs docs page &quot;Create the Google OAuth client&quot; has every step.
      </p>
      <Button
        size="sm"
        variant="tinted"
        className="self-start"
        isPending={open.isPending}
        onClick={() => {
          open.mutate();
        }}
      >
        Open Google Cloud
      </Button>
      <SettingError message={open.isError ? failureMessage(open.error) : null} />
    </div>
  );
}

/** What the client is for, shown while no client is set. */
function ClientHeading({ client }: { readonly client: OAuthClient }) {
  return (
    <div className="flex flex-col gap-0.5">
      <span className="flex items-center gap-2 font-medium">
        Google OAuth client
        <StatusBadge status={oauthClientStatus(client)} />
      </span>
      <span className="text-caption text-pretty text-muted">
        {client.client === "secret_missing"
          ? "The server lost the client secret, so no account can sign in. Paste the secret again."
          : "lifefs signs in to Google through a client from your own Google Cloud project. Create it once."}
      </span>
    </div>
  );
}

function SaveClientButton({
  saveButton,
  isPending,
}: {
  /** A loaded client file moves focus here. */
  readonly saveButton: RefObject<HTMLButtonElement | null>;
  readonly isPending: boolean;
}) {
  return (
    <Button
      ref={saveButton}
      type="submit"
      size="sm"
      variant="primary"
      className="self-start"
      isPending={isPending}
    >
      Save client
    </Button>
  );
}

function ClientFields({
  client,
  idProblem,
  idInput,
  secretInput,
}: {
  readonly client: OAuthClient;
  readonly idProblem: string | null;
  readonly idInput: RefObject<HTMLInputElement | null>;
  readonly secretInput: RefObject<HTMLInputElement | null>;
}) {
  return (
    <>
      <Field label="Client ID" {...(idProblem === null ? {} : { error: idProblem })}>
        {(control) => (
          <Input
            {...control}
            ref={idInput}
            name="client_id"
            required
            autoComplete="off"
            spellCheck={false}
            placeholder={`1234-abc${CLIENT_ID_SUFFIX}`}
            defaultValue={client.client === "not_set" ? "" : client.client_id}
          />
        )}
      </Field>
      <Field label="Client secret" hint="Stored on your server. lifefs never shows it again.">
        {(control) => (
          <Input
            {...control}
            ref={secretInput}
            name="client_secret"
            type="password"
            required
            autoComplete="off"
            spellCheck={false}
          />
        )}
      </Field>
      {client.client === "set" ? (
        <p className="text-caption text-pretty text-muted">
          A different client signs every account out. Each account then signs in again.
        </p>
      ) : null}
    </>
  );
}

function ChangeClientConfirm({
  open,
  accountCount,
  onOpenChange,
  onConfirm,
}: {
  readonly open: boolean;
  readonly accountCount: number;
  readonly onOpenChange: (open: boolean) => void;
  readonly onConfirm: () => void;
}) {
  const accounts = accountCount === 1 ? "1 account" : `${String(accountCount)} accounts`;
  return (
    <Confirm
      open={open}
      onOpenChange={onOpenChange}
      title="Use a different client?"
      description={`This signs out ${accounts}. lifefs revokes their old access at Google, except sign-ins meeting-capture also uses. Each account signs in again with the new client.`}
      action="Change client"
      tone="danger"
      onConfirm={onConfirm}
    />
  );
}

/**
 * The id is checked before it is sent, so a wrong paste fails at once. The secret lives in its
 * input only: it is read when the request goes out and cleared after, so no React state,
 * mutation variable or query cache holds it.
 */
function useClientSubmit(
  client: OAuthClient,
  accountCount: number,
  onSaved: (change: OAuthClientChange) => void,
) {
  const idInput = useRef<HTMLInputElement>(null);
  const secretInput = useRef<HTMLInputElement>(null);
  const saveButton = useRef<HTMLButtonElement>(null);
  const [idProblem, setIdProblem] = useState<string | null>(null);
  const [isConfirmingChange, setIsConfirmingChange] = useState(false);
  const save = useSetOauthClient(() => ({
    clientId: inputText(idInput.current),
    clientSecret: inputText(secretInput.current),
  }));
  const send = () => {
    save.mutate(undefined, {
      onSuccess: (change) => {
        if (secretInput.current !== null) secretInput.current.value = "";
        onSaved(change);
      },
    });
  };
  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    const typedId = inputText(idInput.current);
    if (!typedId.endsWith(CLIENT_ID_SUFFIX)) {
      setIdProblem(`The client ID ends in ${CLIENT_ID_SUFFIX}. Copy it from Google Cloud again.`);
      return;
    }
    setIdProblem(null);
    // A different id drops every refresh token, which only a new sign-in brings back.
    if (client.client === "set" && client.client_id !== typedId && accountCount > 0) {
      setIsConfirmingChange(true);
      return;
    }
    send();
  };
  // The form owns the inputs, so a loaded file fills them here. The secret input is a password
  // field, so focus moves to Save client to show the next step.
  const fillFromFile = (clientId: string, clientSecret: string) => {
    if (idInput.current !== null) idInput.current.value = clientId;
    if (secretInput.current !== null) secretInput.current.value = clientSecret;
    saveButton.current?.focus();
  };
  return {
    idInput,
    secretInput,
    saveButton,
    fillFromFile,
    idProblem,
    isConfirmingChange,
    setIsConfirmingChange,
    save,
    send,
    submit,
  };
}

export function OAuthClientForm({
  client,
  accountCount,
  onSaved,
}: {
  readonly client: OAuthClient;
  /** How many accounts a different client signs out. */
  readonly accountCount: number;
  /** Gets the reply, which says how the revoke of a client change went. */
  readonly onSaved: (change: OAuthClientChange) => void;
}) {
  const form = useClientSubmit(client, accountCount, onSaved);
  return (
    <form
      onSubmit={form.submit}
      aria-label="Google OAuth client"
      className="flex flex-col gap-3 px-3 py-2.5"
    >
      {client.client === "set" ? null : <ClientHeading client={client} />}
      <GuideSteps />
      <ClientFileButton onLoaded={form.fillFromFile} />
      <ClientFields
        client={client}
        idProblem={form.idProblem}
        idInput={form.idInput}
        secretInput={form.secretInput}
      />
      <SaveClientButton saveButton={form.saveButton} isPending={form.save.isPending} />
      <SettingError message={form.save.isError ? failureMessage(form.save.error) : null} />
      <ChangeClientConfirm
        open={form.isConfirmingChange}
        accountCount={accountCount}
        onOpenChange={form.setIsConfirmingChange}
        onConfirm={form.send}
      />
    </form>
  );
}
