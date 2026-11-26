// The Google accounts lifefs reads from (decision 109): any number, each with its own uses and
// health. Adding one runs the server's sign-in in the browser; no step needs Terminal.
import { AsyncView, Skeleton } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../server/api";
import { filledState } from "../server/queries";
import { useGoogleAccounts, useOauthClient, useRemoveAccount } from "../server/google-queries";
import type { GoogleAccounts, OAuthClient, OAuthClientChange } from "../server/schema";
import { AddAccountRow, ClientRow } from "./add-google-account";
import { GoogleAccountRow } from "./google-account-row";
import { clientChangedText, removedText } from "./google-account-words";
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
  anchoredEmail,
  onChangeClient,
}: {
  readonly listed: GoogleAccounts;
  readonly signIn: GoogleSignIn;
  /** The account that carries the `google` anchor, or null when the Add row carries it. */
  readonly anchoredEmail: string | null;
  readonly onChangeClient: () => void;
}) {
  const remove = useRemoveAccount();
  const emails = listed.accounts.map((account) => account.email);
  const copy = listed.drive_copy;
  const isKeeper = (email: string) =>
    copy.copy === "on" && copy.keeper.toLowerCase() === email.toLowerCase();
  return (
    <>
      {listed.accounts.map((account) => {
        const row = (
          <GoogleAccountRow
            key={account.email}
            account={account}
            emails={emails}
            isKeeper={isKeeper(account.email)}
            signIn={signIn}
            onChangeClient={onChangeClient}
            onRemove={() => {
              remove.mutate({ email: account.email, copyBefore: copy });
            }}
          />
        );
        return account.email === anchoredEmail ? (
          <RowAnchor key={account.email} row="google">
            {row}
          </RowAnchor>
        ) : (
          row
        );
      })}
      {remove.isSuccess || remove.isError ? (
        <div className="px-3 py-2.5">
          {remove.isSuccess ? (
            <p role="status" className="text-caption text-pretty text-muted">
              {removedText(
                remove.variables.email,
                remove.data.revoke,
                remove.variables.copyBefore,
                remove.data.drive_copy,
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
  accountCount,
  signIn,
  isChangingClient,
  changedText,
  onToggleClient,
  onClientSaved,
}: {
  readonly client: OAuthClient;
  readonly accountCount: number;
  readonly signIn: GoogleSignIn;
  readonly isChangingClient: boolean;
  /** How the last client change went, kept after the form closes. */
  readonly changedText: string | null;
  readonly onToggleClient: () => void;
  readonly onClientSaved: (change: OAuthClientChange) => void;
}) {
  switch (client.client) {
    case "not_set":
    case "secret_missing":
      return (
        <OAuthClientForm client={client} accountCount={accountCount} onSaved={onClientSaved} />
      );
    case "set":
      return (
        <div className="flex flex-col divide-y divide-line">
          <AddAccountRow hasAccounts={accountCount > 0} signIn={signIn} />
          <ClientRow client={client} isChanging={isChangingClient} onChange={onToggleClient} />
          {isChangingClient ? (
            <OAuthClientForm client={client} accountCount={accountCount} onSaved={onClientSaved} />
          ) : null}
          {changedText === null ? null : (
            <p role="status" className="px-3 py-2.5 text-caption text-pretty text-muted">
              {changedText}
            </p>
          )}
        </div>
      );
  }
}

/**
 * Deep links to Google land on the first account that needs the user. With none, and with a
 * usable client, they land on the Add row.
 */
function anchoredAccountEmail(accounts: GoogleAccounts, client: OAuthClient): string | null {
  if (client.client !== "set") return null;
  return (
    accounts.accounts.find((account) => googleAccountStatus(account) === "needs_you")?.email ?? null
  );
}

function AccountsBody({
  accounts,
  client,
}: {
  readonly accounts: GoogleAccounts;
  readonly client: OAuthClient;
}) {
  const signIn = useGoogleSignIn();
  const [isChangingClient, setIsChangingClient] = useState(false);
  const [changedText, setChangedText] = useState<string | null>(null);
  const anchoredEmail = anchoredAccountEmail(accounts, client);
  const addOrClient = (
    <AddOrClient
      client={client}
      accountCount={accounts.accounts.length}
      signIn={signIn}
      isChangingClient={isChangingClient}
      changedText={changedText}
      onToggleClient={() => {
        setChangedText(null);
        setIsChangingClient(!isChangingClient);
      }}
      onClientSaved={(change) => {
        setChangedText(clientChangedText(change));
        setIsChangingClient(false);
      }}
    />
  );
  return (
    <SettingList label="Google accounts">
      <AccountList
        listed={accounts}
        signIn={signIn}
        anchoredEmail={anchoredEmail}
        onChangeClient={() => {
          setIsChangingClient(true);
        }}
      />
      {anchoredEmail === null ? <RowAnchor row="google">{addOrClient}</RowAnchor> : addOrClient}
    </SettingList>
  );
}

export function AccountsPane() {
  const accounts = useGoogleAccounts();
  const client = useOauthClient();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Accounts">
        The Google accounts lifefs reads calendars and Drive recordings from.
      </PaneHeading>
      <AsyncView
        state={filledState(accounts)}
        loadingLabel="Loading Google accounts"
        loading={<Skeleton className="h-24 w-full rounded-md" />}
      >
        {(listed) => (
          <AsyncView
            state={filledState(client)}
            loadingLabel="Loading the Google OAuth client"
            loading={<Skeleton className="h-24 w-full rounded-md" />}
          >
            {(stored) => <AccountsBody accounts={listed} client={stored} />}
          </AsyncView>
        )}
      </AsyncView>
    </div>
  );
}
