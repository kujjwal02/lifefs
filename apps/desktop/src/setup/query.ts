// The Setup checklist as Settings and the main window read it. Both read the same facts from the
// app: the main window's token cannot read the server's settings, so the app reads them with the
// device token for both.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useCallback } from "react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useRefetchOnWindowFocus } from "../window-focus";
import { type SetupChecklist, type SetupProgress, setupChecklist, setupProgress } from "./steps";
import { useShownTimes } from "../shell/shown-zone";

/** Every query key of the Setup facts, so a write elsewhere rereads them without a copy. */
export const setupKeys = {
  facts: ["desktop", "setup-facts"],
  serverFacts: ["desktop", "setup-server-facts"],
} as const;

/** A grant, a download or a sign-in elsewhere changes a step while the window is open. */
const POLL_MS = 5000;
/** A download reports its progress; a slower poll would make the bar jump. */
const INSTALLING_POLL_MS = 1000;

export type ChecklistRead =
  | { readonly state: "outside_app" }
  | { readonly state: "loading" }
  | { readonly state: "failed"; readonly message: string }
  | {
      readonly state: "read";
      readonly checklist: SetupChecklist;
      readonly progress: SetupProgress;
    };

/** Reads the checklist's facts again when the window regains focus. Call it once per window. */
export function useRefreshSetupOnFocus(): void {
  const client = useQueryClient();
  useRefetchOnWindowFocus(
    useCallback(() => {
      void client.invalidateQueries({ queryKey: setupKeys.facts });
      void client.invalidateQueries({ queryKey: setupKeys.serverFacts });
    }, [client]),
  );
}

/** The checklist, read again on a poll. */
export function useSetupChecklist(): ChecklistRead {
  const local = useQuery({
    queryKey: setupKeys.facts,
    queryFn: () => commands.setupFacts(),
    enabled: isTauri(),
    refetchInterval: (query) =>
      query.state.data?.speech_model.state === "installing" ? INSTALLING_POLL_MS : POLL_MS,
  });
  const server = useQuery({
    queryKey: setupKeys.serverFacts,
    queryFn: () => commands.setupServerFacts(),
    enabled: isTauri(),
    refetchInterval: POLL_MS,
  });
  const times = useShownTimes();
  if (!isTauri()) return { state: "outside_app" };
  if (local.isError) return { state: "failed", message: failureMessage(local.error) };
  if (server.isError) return { state: "failed", message: failureMessage(server.error) };
  if (local.data === undefined || server.data === undefined) return { state: "loading" };
  const checklist = setupChecklist(local.data, server.data, times);
  return { state: "read", checklist, progress: setupProgress(checklist) };
}
