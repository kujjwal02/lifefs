// The macOS permissions as the app reads them, shared by every pane that lists a feature's needs.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useCallback } from "react";
import { commands, type PermissionKind } from "../gen/bindings";
import { keys } from "../server/queries";
import { useRefetchOnWindowFocus } from "../window-focus";

const permissionsKey = keys.macPermissions;

/** Every permission's answer. */
export function usePermissionRows() {
  const permissions = useQuery({
    queryKey: permissionsKey,
    queryFn: () => commands.permissionRows(),
    // Only the app reads macOS permissions.
    enabled: isTauri(),
  });
  return permissions;
}

/** Reads the permissions again when the window regains focus. Call it once per window. */
export function useRefreshPermissionsOnFocus(): void {
  const client = useQueryClient();
  useRefetchOnWindowFocus(
    useCallback(() => {
      void client.invalidateQueries({ queryKey: permissionsKey });
    }, [client]),
  );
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
