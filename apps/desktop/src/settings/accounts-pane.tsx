// The Google accounts lifefs reads from (decision 109): any number, each with its own uses and
// health. Adding one runs the server's sign-in in the browser; no step needs Terminal.
import { Skeleton } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../server/api";
import { useGoogleAccounts, useOauthClient, useRemoveAccount } from "../server/google-queries";
import type { GoogleAccounts, OAuthClient } from "../server/schema";
import { AddAccountRow, ClientRow } from "./add-google-account";
import { GoogleAccountRow } from "./google-account-row";
import { removedText } from "./google-account-words";
import { type GoogleSignIn, useGoogleSignIn } from "./google-sign-in";
import { OAuthClientForm } from "./oauth-client-form";
import { googleAccountStatus, oauthClientStatus, type RowStatus } from "./row-status";
import { RowAnchor } from "./row-anchor";
import { PaneHeading, SettingError, SettingList } from "./rows";

/** Every Accounts row's status, for the pane's Needs you dot. */
export function useAccountsStatuses(): RowStatus[] {
  const accounts = useGoogleAccounts().data?.accounts ?? [];
  const client = useOauthClient().data;
  return [
    ...(client === undefined ? [] : [oauthClientStatus(client)]),
    ...accounts.map(googleAccountStatus),
  ];
}

function AccountList({
  listed,
  signIn,
}: {
  readonly listed: GoogleAccounts;
  readonly signIn: GoogleSignIn;
}) {
  const remove = useRemoveAccount();
  const emails = listed.accounts.map((account) => account.email);
  const keeper = listed.recordings_keeper;
  const isKeeper = (email: string) =>
    keeper.keeper === "account" && keeper.email.toLowerCase() === email.toLowerCase();
  return (
    <>
      {listed.accounts.map((account) => (
        <GoogleAccountRow
          key={account.email}
          account={account}
          emails={emails}
          isKeeper={isKeeper(account.email)}
          signIn={signIn}
          onRemove={() => {
            remove.mutate({ email: account.email, keptRecordings: isKeeper(account.email) });
          }}
        />
      ))}
      {remove.isSuccess || remove.isError ? (
        <div className="px-3 py-2.5">
          {remove.isSuccess ? (
            <p role="status" className="text-caption text-pretty text-muted">
              {removedText(
                remove.variables.email,
                remove.data.revoke,
                remove.variables.keptRecordings,
              )}
            </p>
          ) : (
            <SettingError message={failureMessage(remove.error)} />
          )}
        </div>
      ) : null}
    </>
  );
}

/** With no usable client, the form takes the Add row's place: no sign-in can start without it. */
function AddOrClient({
  client,
  hasAccounts,
  signIn,
}: {
  readonly client: OAuthClient;
  readonly hasAccounts: boolean;
  readonly signIn: GoogleSignIn;
}) {
  const [isChangingClient, setIsChangingClient] = useState(false);
  switch (client.client) {
    case "not_set":
    case "secret_missing":
      return <OAuthClientForm client={client} />;
    case "set":
      return (
        <div className="flex flex-col divide-y divide-line">
          <AddAccountRow hasAccounts={hasAccounts} signIn={signIn} />
          <ClientRow
            client={client}
            isChanging={isChangingClient}
            onChange={() => {
              setIsChangingClient(!isChangingClient);
            }}
          />
          {isChangingClient ? (
            <OAuthClientForm
              client={client}
              onSaved={() => {
                setIsChangingClient(false);
              }}
            />
          ) : null}
        </div>
      );
  }
}

export function AccountsPane() {
  const accounts = useGoogleAccounts();
  const client = useOauthClient();
  const signIn = useGoogleSignIn();
  const failed = accounts.isError ? accounts.error : client.isError ? client.error : null;
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Accounts">
        The Google accounts lifefs reads calendars and Drive recordings from.
      </PaneHeading>
      {failed !== null ? (
        <SettingError message={failureMessage(failed)} />
      ) : accounts.data === undefined || client.data === undefined ? (
        <Skeleton className="h-24 w-full rounded-md" />
      ) : (
        <SettingList label="Google accounts">
          <AccountList listed={accounts.data} signIn={signIn} />
          <RowAnchor row="google">
            <AddOrClient
              client={client.data}
              hasAccounts={accounts.data.accounts.length > 0}
              signIn={signIn}
            />
          </RowAnchor>
        </SettingList>
      )}
    </div>
  );
}
