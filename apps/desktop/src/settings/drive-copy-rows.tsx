// The two switches that decide what happens to a call's recording after the call: copy it to
// Google Drive, and remove it from this Mac once Drive holds the copy.
import { Button, Switch } from "@lifefs/ui";
import { useEffect } from "react";
import { failureMessage } from "../server/api";
import type { OwnerSettings } from "../server/schema";
import { useChangeSetting, useOwnerSettings } from "../server/settings-queries";
import { openSettingsPane } from "./open-pane";
import type { RowStatus } from "./row-status";
import { SettingCell, SettingError } from "./rows";
import { StatusBadge } from "./status-badge";

/**
 * No account keeps recordings, and either the switch is on (the account went away after) or the
 * server just refused to turn it on.
 */
function archiveNeedsAccount(owner: OwnerSettings, isRefused: boolean): boolean {
  return owner.archive_account === "not_chosen" && (owner.media_archive_enabled || isRefused);
}

function archiveStatus(owner: OwnerSettings, isRefused: boolean): RowStatus {
  if (archiveNeedsAccount(owner, isRefused)) return "needs_you";
  return owner.media_archive_enabled ? "on" : "off";
}

/** The Storage rows' statuses, for the pane's Needs you dot. */
export function useStorageStatuses(): RowStatus[] {
  const owner = useOwnerSettings().data;
  return owner === undefined ? [] : [archiveStatus(owner, false)];
}

const accountReason =
  "No Google account keeps recordings. Connect Drive in Accounts and choose one, then turn this on.";

function ArchiveSwitch({ owner }: { readonly owner: OwnerSettings }) {
  const change = useChangeSetting();
  const { reset } = change;
  // The refusal names a missing account. Once an account keeps recordings, it no longer holds.
  useEffect(() => {
    if (owner.archive_account === "chosen") reset();
  }, [owner.archive_account, reset]);
  const isRefused = change.isError && owner.archive_account === "not_chosen";
  const needsAccount = archiveNeedsAccount(owner, isRefused);
  return (
    <SettingCell>
      <Switch
        label={
          <span className="flex items-center gap-2">
            Copy recordings to Google Drive
            <StatusBadge status={archiveStatus(owner, isRefused)} />
          </span>
        }
        hint="Sends each call's audio and video to the Drive of the account that keeps recordings."
        checked={owner.media_archive_enabled}
        isPending={change.isPending}
        onCheckedChange={(isOn) => {
          change.mutate({ field: "media_archive_enabled", value: isOn });
        }}
      />
      {needsAccount ? (
        <div className="mt-2 flex items-center justify-between gap-4">
          <p role="alert" className="text-caption text-pretty text-muted">
            {change.isError ? failureMessage(change.error) : accountReason}
          </p>
          <Button
            size="sm"
            variant="primary"
            onClick={() => {
              void openSettingsPane("accounts");
            }}
          >
            Open Accounts
          </Button>
        </div>
      ) : (
        <SettingError message={change.isError ? failureMessage(change.error) : null} />
      )}
    </SettingCell>
  );
}

function PurgeSwitch({ owner }: { readonly owner: OwnerSettings }) {
  const change = useChangeSetting();
  return (
    <SettingCell>
      <Switch
        label="Remove recordings from this Mac after the copy"
        hint="Once the time below has passed and Drive holds a checked copy, this Mac deletes the call's files. Needs the copy to Drive."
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

/** The two switches. */
export function DriveCopyRows({ owner }: { readonly owner: OwnerSettings }) {
  return (
    <>
      <ArchiveSwitch owner={owner} />
      <PurgeSwitch owner={owner} />
    </>
  );
}
