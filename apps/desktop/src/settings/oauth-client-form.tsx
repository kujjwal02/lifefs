// The Google OAuth client (decision 109): the owner pastes the id and secret of a Desktop app
// client from their own Google Cloud project, once. No sign-in starts without it.
import { Button, Field, Input } from "@lifefs/ui";
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { type RefObject, type SyntheticEvent, useRef, useState } from "react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useSetOauthClient } from "../server/google-queries";
import type { OAuthClient } from "../server/schema";
import { oauthClientStatus } from "./row-status";
import { SettingError } from "./rows";
import { StatusBadge } from "./status-badge";

/** Every Google OAuth client id ends with this. */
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
        <li>Create an OAuth client of type Desktop app. Paste its ID and secret below.</li>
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

/**
 * The id is checked here before it is sent, so a wrong paste fails at once. The secret lives in
 * its input only: it is read when the request goes out and cleared after, so no React state,
 * mutation variable or query cache holds it.
 */
export function OAuthClientForm({
  client,
  onSaved,
}: {
  readonly client: OAuthClient;
  readonly onSaved?: () => void;
}) {
  const idInput = useRef<HTMLInputElement>(null);
  const secretInput = useRef<HTMLInputElement>(null);
  const [idProblem, setIdProblem] = useState<string | null>(null);
  const save = useSetOauthClient(() => ({
    clientId: inputText(idInput.current),
    clientSecret: inputText(secretInput.current),
  }));
  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    if (!inputText(idInput.current).endsWith(CLIENT_ID_SUFFIX)) {
      setIdProblem(`The client ID ends in ${CLIENT_ID_SUFFIX}. Copy it from Google Cloud again.`);
      return;
    }
    setIdProblem(null);
    save.mutate(undefined, {
      onSuccess: () => {
        if (secretInput.current !== null) secretInput.current.value = "";
        onSaved?.();
      },
    });
  };
  return (
    <form
      onSubmit={submit}
      aria-label="Google OAuth client"
      className="flex flex-col gap-3 px-3 py-2.5"
    >
      {client.client === "set" ? null : <ClientHeading client={client} />}
      <GuideSteps />
      <ClientFields
        client={client}
        idProblem={idProblem}
        idInput={idInput}
        secretInput={secretInput}
      />
      <Button
        type="submit"
        size="sm"
        variant="primary"
        className="self-start"
        isPending={save.isPending}
      >
        Save client
      </Button>
      <SettingError message={save.isError ? failureMessage(save.error) : null} />
    </form>
  );
}
