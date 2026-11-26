// Which account's Drive keeps new recordings (decision 109): one account that allows Drive, or
// none. A change moves new copies only; older copies stay where they are and still play.
import { Button, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import { useOpenSettings } from "../open-settings";
import { failureMessage } from "../server/api";
import { useGoogleAccounts, useSetRecordingsKeeper } from "../server/google-queries";
import type { GoogleAccounts, RecordingsKeeper } from "../server/schema";
import { SettingError, SettingRow } from "./rows";

/** The scope a keeper's grant needs to write recordings to its Drive. */
const DRIVE_FILE_SCOPE = "https://www.googleapis.com/auth/drive.file";

/** The select's value for no account. An email never has this form. */
const NO_ACCOUNT = "no-account";

function keeperValue(keeper: RecordingsKeeper): string {
  switch (keeper.keeper) {
    case "account":
      return keeper.email;
    case "no_account":
      return NO_ACCOUNT;
  }
}

/** Accounts whose grant allows Drive, plus the current keeper even if its grant lost the scope. */
function keeperOptions(listed: GoogleAccounts): SelectOption<string>[] {
  const current = keeperValue(listed.recordings_keeper);
  const allowed = listed.accounts
    .filter(
      (account) => account.granted_scopes.includes(DRIVE_FILE_SCOPE) || account.email === current,
    )
    .map((account) => ({ value: account.email, label: account.email }));
  return [...allowed, { value: NO_ACCOUNT, label: "None, keep them on this Mac" }];
}

function keeperOf(value: string): RecordingsKeeper {
  return value === NO_ACCOUNT ? { keeper: "no_account" } : { keeper: "account", email: value };
}

/** The chosen account's grant lacks Drive; the server changed nothing. */
function KeeperRefusal({ email }: { readonly email: string }) {
  const openSettings = useOpenSettings();
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-4">
        <p role="alert" className="text-caption text-pretty text-muted">
          {email} has not allowed Drive. Sign it in again in Accounts, then choose it.
        </p>
        <Button
          size="sm"
          variant="primary"
          onClick={() => {
            openSettings.openRow("google");
          }}
        >
          Open Accounts
        </Button>
      </div>
      <SettingError message={openSettings.errorMessage} />
    </div>
  );
}

function KeeperSelect({ listed }: { readonly listed: GoogleAccounts }) {
  const change = useSetRecordingsKeeper();
  const openSettings = useOpenSettings();
  const options = keeperOptions(listed);
  const hasDriveAccount = options.length > 1;
  const refusal = change.data?.outcome === "needs_sign_in" ? change.data : null;
  return (
    <SettingRow
      title="Keep recordings in"
      subtitle={
        hasDriveAccount
          ? "New recordings are copied to this account's Drive. Copies made before stay where they are and still play."
          : "No signed-in account allows Drive. Add one in Accounts."
      }
      control={
        hasDriveAccount ? (
          <Select
            aria-label="Keep recordings in"
            className="w-56"
            value={keeperValue(listed.recordings_keeper)}
            options={options}
            isPending={change.isPending}
            onValueChange={(value) => {
              change.mutate(keeperOf(value));
            }}
          />
        ) : (
          <Button
            size="sm"
            variant="tinted"
            onClick={() => {
              openSettings.openRow("google");
            }}
          >
            Open Accounts
          </Button>
        )
      }
      detail={
        <>
          {refusal === null ? null : <KeeperRefusal email={refusal.email} />}
          <SettingError message={change.isError ? failureMessage(change.error) : null} />
          <SettingError message={openSettings.errorMessage} />
        </>
      }
    />
  );
}

export function RecordingsKeeperRow() {
  const accounts = useGoogleAccounts();
  if (accounts.isError) {
    return (
      <SettingRow
        title="Keep recordings in"
        detail={<SettingError message={failureMessage(accounts.error)} />}
      />
    );
  }
  if (accounts.data === undefined) {
    return (
      <SettingRow title="Keep recordings in" subtitle={<Skeleton className="mt-1 h-3 w-48" />} />
    );
  }
  return <KeeperSelect listed={accounts.data} />;
}
