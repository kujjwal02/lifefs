// The accounts lifefs reads from. One Google account today, used by Calendar and Drive.
import { Skeleton } from "@lifefs/ui";
import { failureMessage } from "../server/api";
import { sourceName } from "../sources";
import { useDriveConnection, useDriveStreamAccess, useSourcesHealth } from "../server/queries";
import { DriveRow, DriveStreamRow } from "./drive-rows";
import { GoogleSignInSteps } from "./google-sign-in";
import { driveStatus, driveStreamStatus, type RowStatus, sourceStatus } from "./row-status";
import { RowAnchor } from "./row-anchor";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { healthOf, SourceSwitch } from "./source-switch";

/** Every Accounts row's status, for the pane's Needs you dot. */
export function useAccountsStatuses(): RowStatus[] {
  const calendar = healthOf(useSourcesHealth().data, "google-calendar");
  const drive = useDriveConnection().data;
  const stream = useDriveStreamAccess().data;
  return [
    ...(calendar === undefined ? [] : [sourceStatus(calendar.connection)]),
    ...(drive === undefined ? [] : [driveStatus(drive)]),
    ...(stream === undefined ? [] : [driveStreamStatus(stream)]),
  ];
}

function CalendarRow() {
  const sources = useSourcesHealth();
  const calendar = healthOf(sources.data, "google-calendar");
  if (sources.isError) {
    return (
      <div className="px-3 py-2.5">
        <SettingError message={failureMessage(sources.error)} />
      </div>
    );
  }
  if (sources.data === undefined) return <Skeleton className="m-3 h-8 w-64" />;
  if (calendar === undefined) {
    return (
      <SettingRow
        title={sourceName("google-calendar")}
        status="not_set_up"
        subtitle="Not connected. Sign in to name calls from your calendar."
        detail={<GoogleSignInSteps grant="google-calendar" />}
      />
    );
  }
  return (
    <SourceSwitch health={calendar}>
      {sourceStatus(calendar.connection) === "needs_you" ? (
        <div className="px-3 pb-3">
          <GoogleSignInSteps grant="google-calendar" />
        </div>
      ) : null}
    </SourceSwitch>
  );
}

export function AccountsPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Accounts">
        The Google account lifefs reads your calendar and Drive from.
      </PaneHeading>
      <SettingList label="Google">
        <RowAnchor row="google">
          <CalendarRow />
        </RowAnchor>
        <DriveRow />
        <DriveStreamRow />
      </SettingList>
    </div>
  );
}
