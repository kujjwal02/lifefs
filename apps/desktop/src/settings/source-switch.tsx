// One source's row: its name, status and pause switch, with what the source needs under it.
import { Switch } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import type { ReactNode } from "react";
import { useShownTimes } from "../shell/shown-zone";
import { failureMessage } from "../server/api";
import { DEVICE_PAUSE_OUTSIDE_APP, isDeviceSource, useSetSourcePaused } from "../server/queries";
import type { SourceHealth, SourceKind } from "../server/schema";
import { sourceName, sourcePurpose } from "../sources";
import { sourceStatus } from "./row-status";
import { SettingCell, SettingError } from "./rows";
import { StatusBadge } from "./status-badge";

/** What a pause of a device source does, so the user knows a call in progress goes on. */
function pauseScope(health: SourceHealth): string | null {
  if (!isDeviceSource(health.source)) return null;
  return health.connection === "paused"
    ? "New calls are not recorded"
    : "Turning off stops new calls; a call in progress records to its end";
}

/** Why the status is what it is, when the purpose alone does not say. */
function stateCaption(health: SourceHealth): string | null {
  switch (health.connection) {
    case "healthy":
    case "paused":
      return null;
    case "degraded":
      return "Some pulls failed. lifefs tries again on its own";
    case "needs_auth":
      return "The sign-in expired or was removed. Sign in again with the steps below";
  }
}

export function SourceSwitch({
  health,
  children,
}: {
  readonly health: SourceHealth;
  /** What the source needs, such as permissions or sign-in steps, shown under its switch. */
  readonly children?: ReactNode;
}) {
  const times = useShownTimes();
  const setPaused = useSetSourcePaused();
  const isOutsideApp = isDeviceSource(health.source) && !isTauri();
  // The field is absent or null when no pull has finished.
  const syncedAt = health.last_synced_at ?? null;
  const synced = syncedAt === null ? "" : ` · last sync ${times.clock(syncedAt)}`;
  // Outside the app the switch cannot act, but the source's job and sync time still hold.
  const caption = [
    stateCaption(health),
    isOutsideApp ? DEVICE_PAUSE_OUTSIDE_APP : pauseScope(health),
  ]
    .filter((line) => line !== null)
    .map((line) => line.replace(/\.$/, ""))
    .join(". ");
  return (
    <div className="flex flex-col">
      <SettingCell>
        <Switch
          label={
            <span className="flex items-center gap-2">
              {sourceName(health.source)}
              <StatusBadge status={sourceStatus(health.connection)} />
            </span>
          }
          hint={
            <>
              {sourcePurpose(health.source)}
              {synced}
              {caption === "" ? null : (
                <>
                  <br />
                  {caption}.
                </>
              )}
            </>
          }
          checked={health.connection !== "paused"}
          disabled={isOutsideApp}
          isPending={setPaused.isPending}
          onCheckedChange={(isOn) => {
            setPaused.mutate({ source: health.source, isPaused: !isOn });
          }}
        />
        <SettingError message={setPaused.isError ? failureMessage(setPaused.error) : null} />
      </SettingCell>
      {children}
    </div>
  );
}

/** The listed health of `source`, when the server lists it. */
export function healthOf(
  list: readonly SourceHealth[] | undefined,
  source: SourceKind,
): SourceHealth | undefined {
  return list?.find((health) => health.source === source);
}
