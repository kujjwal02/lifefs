// A feature's macOS permissions, listed under the feature that needs them (decision 109).
import { Button, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import type { NextCall, PermissionKind, PermissionRow, PermissionState } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { usePermissionRows, useRequestPermission } from "./permissions-query";
import { type PermissionImportance, permissionStatus, type RowStatus } from "./row-status";
import { RequirementRow, SettingError } from "./rows";

/** The permissions a Settings row lists. Input Monitoring and Calendar are read but no feature uses them. */
export type ListedPermission = Exclude<PermissionKind, "input_monitoring" | "calendar">;

function permissionName(permission: ListedPermission): string {
  switch (permission) {
    case "microphone":
      return "Microphone access";
    case "system_audio":
      return "System Audio Recording access";
    case "screen_recording":
      return "Screen Recording access";
    case "accessibility":
      return "Accessibility access";
    case "notifications":
      return "Notifications";
  }
}

/** Why a refusal matters, as the row's one-sentence reason. */
function refusedReason(permission: ListedPermission): string {
  switch (permission) {
    case "microphone":
      return "Your voice is not recorded. Turn on lifefs in System Settings.";
    case "system_audio":
      return "The other people in a call are not recorded. Turn on lifefs in System Settings.";
    case "screen_recording":
      return "Call window video is not recorded; Meet tab video still records. Turn on lifefs in System Settings.";
    case "accessibility":
      return "Huddle captions are not read, and Meet tab video needs a click. Turn on lifefs in System Settings.";
    case "notifications":
      return "macOS hides lifefs alerts. Turn them on in System Settings.";
  }
}

/** The button names what a click does: a first ask shows the macOS prompt. */
function actionWords(answer: PermissionState): string | null {
  switch (answer) {
    case "granted":
      return null;
    case "denied":
      return "Open System Settings";
    case "not_determined":
      return "Grant";
    case "unknown":
      return "Grant";
  }
}

/**
 * How much a refusal matters to a feature: always, never, or while the next call on this Mac
 * asks for the permission, which the app decides by the same rule as the menu's refusal rows.
 */
export type NeedImportance = PermissionImportance | "while_next_call_asks";

function importanceOf(importance: NeedImportance, row: PermissionRow): PermissionImportance {
  switch (importance) {
    case "required":
      return "required";
    case "optional":
      return "optional";
    case "while_next_call_asks":
      return nextCallImportance(row.next_call);
  }
}

function nextCallImportance(nextCall: NextCall): PermissionImportance {
  switch (nextCall) {
    case "asks":
      return "required";
    case "skips":
      return "optional";
  }
}

function OnePermission({
  row,
  purpose,
  importance,
}: {
  readonly row: PermissionRow & { readonly permission: ListedPermission };
  readonly purpose: string;
  readonly importance: NeedImportance;
}) {
  const request = useRequestPermission();
  const words = actionWords(row.answer);
  const status = permissionStatus(row.permission, row.answer, importanceOf(importance, row));
  return (
    <div className="flex flex-col">
      <RequirementRow
        title={permissionName(row.permission)}
        subtitle={row.answer === "denied" ? refusedReason(row.permission) : purpose}
        status={status}
        control={
          words === null ? undefined : (
            <Button
              size="sm"
              isPending={request.isPending}
              onClick={() => {
                request.mutate(row.permission);
              }}
            >
              {words}
            </Button>
          )
        }
      />
      <div className="pl-7">
        <SettingError message={request.isError ? failureMessage(request.error) : null} />
      </div>
    </div>
  );
}

function isListed(
  row: PermissionRow,
  permission: ListedPermission,
): row is PermissionRow & { readonly permission: ListedPermission } {
  return row.permission === permission;
}

/** A permission a feature needs and what the feature uses it for. */
export interface PermissionNeed {
  readonly permission: ListedPermission;
  readonly purpose: string;
  /** Required when a feature the user turned on needs it; optional when only an extra does. */
  readonly importance: NeedImportance;
}

/** The statuses of `needs` among `rows`, for the pane's Needs you dot. */
export function permissionStatuses(
  rows: readonly PermissionRow[] | undefined,
  needs: readonly PermissionNeed[],
): RowStatus[] {
  return needs.flatMap((need) =>
    (rows ?? [])
      .filter((row) => row.permission === need.permission)
      .map((row) =>
        permissionStatus(row.permission, row.answer, importanceOf(need.importance, row)),
      ),
  );
}

/** The permissions under a feature row, in the order given. */
export function PermissionNeeds({ needs }: { readonly needs: readonly PermissionNeed[] }) {
  const permissions = usePermissionRows();
  // Only the app reads macOS permissions; a browser window lists the features alone.
  if (!isTauri()) return null;
  if (permissions.isError) {
    return (
      <div className="pr-3 pb-2 pl-7">
        <SettingError message={failureMessage(permissions.error)} />
      </div>
    );
  }
  if (permissions.data === undefined) {
    return <Skeleton className="mx-7 mb-2 h-4 w-48" />;
  }
  const rows = permissions.data;
  return (
    <div className="flex flex-col pb-1.5">
      {needs.flatMap((need) =>
        rows
          .filter((row) => isListed(row, need.permission))
          .map((row) => (
            <OnePermission
              key={need.permission}
              row={row}
              purpose={need.purpose}
              importance={need.importance}
            />
          )),
      )}
    </div>
  );
}
