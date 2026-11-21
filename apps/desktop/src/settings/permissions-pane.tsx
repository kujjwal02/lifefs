import { AsyncView, Badge, type BadgeTone, Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import {
  commands,
  type PermissionAnswer,
  type PermissionKind,
  type PermissionRow,
} from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const key = ["desktop", "permissions"] as const;

const permissionOrder = [
  "microphone",
  "system_audio",
  "screen_recording",
  "accessibility",
  "input_monitoring",
  "calendar",
  "notifications",
] as const satisfies readonly PermissionKind[];

function permissionName(permission: PermissionKind): string {
  switch (permission) {
    case "microphone":
      return "Microphone";
    case "system_audio":
      return "System audio";
    case "screen_recording":
      return "Screen recording";
    case "accessibility":
      return "Accessibility";
    case "input_monitoring":
      return "Input monitoring";
    case "calendar":
      return "Calendar";
    case "notifications":
      return "Notifications";
  }
}

function permissionPurpose(permission: PermissionKind): string {
  switch (permission) {
    case "microphone":
      return "Your voice in calls";
    case "system_audio":
      return "The other people in a call";
    case "screen_recording":
      return "Slack huddle video";
    case "accessibility":
      return "Slack huddle captions, and the key press that starts Meet tab video";
    case "input_monitoring":
      return "Not used yet";
    case "calendar":
      return "Matching calls to events";
    case "notifications":
      return "Note ready alerts";
  }
}

function answerBadge(answer: PermissionAnswer): {
  readonly tone: BadgeTone;
  readonly word: string;
} {
  switch (answer) {
    case "granted":
      return { tone: "success", word: "Granted" };
    case "denied":
      return { tone: "danger", word: "Denied" };
    case "not_determined":
      return { tone: "warning", word: "Not asked" };
    case "unknown":
      return { tone: "neutral", word: "Unknown" };
  }
}

function usePermissionRows() {
  const permissions = useQuery({ queryKey: key, queryFn: () => commands.permissionRows() });
  const { refetch } = permissions;
  useEffect(() => {
    // The user grants a permission in System Settings, so the answer changes while this window
    // is in the background. The window stays visible, so the query's own focus check misses it.
    const onFocus = () => void refetch();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
    };
  }, [refetch]);
  return permissions;
}

function PermissionRows({ rows }: { readonly rows: readonly PermissionRow[] }) {
  const client = useQueryClient();
  const request = useMutation({
    mutationFn: (permission: PermissionKind) => commands.requestPermission(permission),
    onSuccess: (rowsAfterRequest) => {
      client.setQueryData(key, rowsAfterRequest);
    },
  });
  const ordered = permissionOrder.flatMap((permission) =>
    rows.filter((row) => row.permission === permission),
  );
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Permissions">
        {ordered.map((row) => {
          const badge = answerBadge(row.answer);
          return (
            <SettingRow
              key={row.permission}
              title={
                <span className="flex items-center gap-2">
                  {permissionName(row.permission)}
                  <Badge tone={badge.tone}>{badge.word}</Badge>
                </span>
              }
              subtitle={permissionPurpose(row.permission)}
              control={
                row.answer === "granted" ? undefined : (
                  <Button
                    size="sm"
                    isPending={request.isPending}
                    onClick={() => {
                      request.mutate(row.permission);
                    }}
                  >
                    Request
                  </Button>
                )
              }
            />
          );
        })}
      </SettingList>
      <SettingError message={request.isError ? failureMessage(request.error) : null} />
    </div>
  );
}

export function PermissionsPane() {
  const permissions = usePermissionRows();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Permissions">What macOS lets lifefs use, and what for.</PaneHeading>
      <AsyncView
        state={asyncState(permissions, (rows) => rows.length === 0)}
        loadingLabel="Loading permissions"
        loading={<Skeleton className="h-80 w-full rounded-md" />}
        empty={{ title: "No permissions listed" }}
      >
        {(rows) => <PermissionRows rows={rows} />}
      </AsyncView>
    </div>
  );
}
