// What happens to a call's recording after the call (decision 109): the copy to Google Drive,
// off or on to one account that allows Drive, and the removal from this Mac once Drive holds the
// copy. A keeper change moves new copies only; older copies stay in their account and still play.
import { Button, Select, type SelectOption, Skeleton, Switch } from "@lifefs/ui";
import { useOpenSettings } from "../open-settings";
import { failureMessage } from "../server/api";
import { useGoogleAccounts, useSetDriveCopy } from "../server/google-queries";
import type { DriveCopy, DriveCopyChoice, GoogleAccounts, OwnerSettings } from "../server/schema";
import { useChangeSetting, useOwnerSettings } from "../server/settings-queries";
import { useGoogleSignIn, isSignInFor } from "./google-sign-in";
import { driveCopyStatus, type RowStatus } from "./row-status";
import { SettingCell, SettingError, SettingRow } from "./rows";
import { SignInProgress } from "./sign-in-progress";
import { StatusBadge } from "./status-badge";

/** The Storage rows' statuses, for the pane's Needs you dot. */
export function useStorageStatuses(): RowStatus[] {
  const copy = useGoogleAccounts().data?.drive_copy;
  return copy === undefined ? [] : [driveCopyStatus(copy)];
}

/** The scope a keeper's grant needs to write recordings to its Drive. */
const DRIVE_FILE_SCOPE = "https://www.googleapis.com/auth/drive.file";

/** The select's value for the copy off. An email always holds an "@", so none is this. */
const COPY_OFF = "off";

const copyTitle = "Copy recordings to Google Drive";

function copyValue(copy: DriveCopy): string {
  switch (copy.copy) {
    case "off":
      return COPY_OFF;
    case "on":
      return copy.keeper;
  }
}

function copyChoice(value: string): DriveCopyChoice {
  return value === COPY_OFF ? { copy: "off" } : { copy: "on", keeper: value };
}

/** Off, then each account whose grant allows Drive, plus the keeper even if its grant lost it. */
function copyOptions(listed: GoogleAccounts): SelectOption<string>[] {
  const current = copyValue(listed.drive_copy);
  const allowed = listed.accounts
    .filter(
      (account) => account.granted_scopes.includes(DRIVE_FILE_SCOPE) || account.email === current,
    )
    .map((account) => ({ value: account.email, label: account.email }));
  return [{ value: COPY_OFF, label: "Off" }, ...allowed];
}

/** The account whose Drive permission is missing, or `null` when the copy needs no sign-in. */
function accountToSignIn(listed: GoogleAccounts, refusedEmail: string | null): string | null {
  if (refusedEmail !== null) return refusedEmail;
  return listed.drive_copy.copy === "on" && driveCopyStatus(listed.drive_copy) === "needs_you"
    ? listed.drive_copy.keeper
    : null;
}

/** Why the account must sign in before the copy can use it. */
function copyProblem(email: string, isRefused: boolean): string {
  return isRefused
    ? `${email} has not allowed Drive. Sign it in again, then choose it.`
    : `${email} needs to sign in again before new recordings can be copied.`;
}

/** Asks Google for Drive only. The account's Drive playback switch stays as it is. */
function DriveSignIn({ email, problem }: { readonly email: string; readonly problem: string }) {
  const signIn = useGoogleSignIn();
  const target = { kind: "account", email } as const;
  const isBusy =
    isSignInFor(signIn, target) &&
    (signIn.stage.stage === "starting" || signIn.stage.stage === "waiting");
  return (
    <>
      <div className="flex items-center justify-between gap-4">
        <p role="alert" className="text-caption text-pretty text-muted">
          {problem}
        </p>
        <Button
          size="sm"
          variant="primary"
          disabled={signIn.canSignIn.kind === "server_elsewhere"}
          isPending={isBusy}
          onClick={() => {
            signIn.begin({ target, uses: [], scopesOnly: ["drive_playback"] });
          }}
        >
          Sign in again
        </Button>
      </div>
      {signIn.canSignIn.kind === "server_elsewhere" ? (
        <p className="text-caption text-pretty text-muted">{signIn.canSignIn.reason}</p>
      ) : null}
      <SignInProgress signIn={signIn} target={target} />
    </>
  );
}

/** The way to Accounts, where an account is added. */
function AccountsFix() {
  const openSettings = useOpenSettings();
  return (
    <>
      <div className="flex items-center justify-between gap-4">
        <span />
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
    </>
  );
}

function CopySelect({ listed }: { readonly listed: GoogleAccounts }) {
  const change = useSetDriveCopy();
  const options = copyOptions(listed);
  const refusedEmail = change.data?.outcome === "needs_sign_in" ? change.data.email : null;
  const signInEmail = accountToSignIn(listed, refusedEmail);
  const hasDriveAccount = options.length > 1;
  return (
    <SettingRow
      title={
        <span className="flex items-center gap-2">
          {copyTitle}
          <StatusBadge status={driveCopyStatus(listed.drive_copy)} />
        </span>
      }
      subtitle={
        hasDriveAccount
          ? "Sends each new call's audio and video to the chosen account's Drive. Copies made before stay where they are and still play."
          : "No signed-in account allows Drive. Add one in Accounts."
      }
      control={
        <Select
          aria-label={copyTitle}
          className="w-56"
          value={copyValue(listed.drive_copy)}
          options={options}
          isPending={change.isPending}
          onValueChange={(value) => {
            change.mutate(copyChoice(value));
          }}
        />
      }
      detail={
        <>
          {signInEmail === null ? null : (
            <DriveSignIn
              key={signInEmail}
              email={signInEmail}
              problem={copyProblem(signInEmail, refusedEmail !== null)}
            />
          )}
          {signInEmail === null && !hasDriveAccount ? <AccountsFix /> : null}
          <SettingError message={change.isError ? failureMessage(change.error) : null} />
        </>
      }
    />
  );
}

/** The Drive copy row, from the accounts list that holds it. */
export function DriveCopyRow() {
  const accounts = useGoogleAccounts();
  if (accounts.isError) {
    return (
      <SettingRow
        title={copyTitle}
        detail={<SettingError message={failureMessage(accounts.error)} />}
      />
    );
  }
  if (accounts.data === undefined) {
    return <SettingRow title={copyTitle} subtitle={<Skeleton className="mt-1 h-3 w-48" />} />;
  }
  return <CopySelect listed={accounts.data} />;
}

function PurgeSwitch({
  owner,
  isCopyOn,
}: {
  readonly owner: OwnerSettings;
  readonly isCopyOn: boolean;
}) {
  const change = useChangeSetting();
  // A Remove switch that is already on stays reachable, so the user can turn it off.
  const needsCopyFirst = !isCopyOn && !owner.media_purge_enabled;
  return (
    <SettingCell>
      <Switch
        label="Remove recordings from this Mac after the copy"
        hint={
          isCopyOn
            ? "Once the time below has passed and Drive holds a checked copy, this Mac deletes the call's files."
            : "Works only while the copy to Drive is on. With the copy off, no file is removed."
        }
        disabled={needsCopyFirst}
        checked={owner.media_purge_enabled}
        isPending={change.isPending}
        onCheckedChange={(isOn) => {
          change.mutate({ field: "media_purge_enabled", value: isOn });
        }}
      />
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </SettingCell>
  );
}

/** The removal switch, which reads the copy from the accounts list. */
export function PurgeRow() {
  const owner = useOwnerSettings();
  const copy = useGoogleAccounts().data?.drive_copy;
  if (owner.isError) {
    return (
      <SettingRow
        title="Remove recordings from this Mac after the copy"
        detail={<SettingError message={failureMessage(owner.error)} />}
      />
    );
  }
  if (owner.data === undefined || copy === undefined) {
    return <Skeleton className="m-3 h-10 rounded-md" />;
  }
  return <PurgeSwitch owner={owner.data} isCopyOn={copy.copy === "on"} />;
}
