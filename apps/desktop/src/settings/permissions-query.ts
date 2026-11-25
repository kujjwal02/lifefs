// The macOS permissions as the app reads them, shared by every pane that lists a feature's needs.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { commands, type PermissionKind } from "../gen/bindings";

const permissionsKey = ["desktop", "permissions"] as const;

/** Every permission's answer, read again whenever the window gains focus. */
export function usePermissionRows() {
  const permissions = useQuery({
    queryKey: permissionsKey,
    queryFn: () => commands.permissionRows(),
    // Only the app reads macOS permissions.
    enabled: isTauri(),
  });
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

/** Asks macOS, or opens System Settings when macOS already asked once. */
export function useRequestPermission() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (permission: PermissionKind) => commands.requestPermission(permission),
    onSuccess: (rowsAfterRequest) => {
      client.setQueryData(permissionsKey, rowsAfterRequest);
    },
  });
}
