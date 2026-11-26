// The Setup checklist as Settings and the main window read it. Both read the same facts from the
// app: the main window's token cannot read the server's settings, so the app reads them with the
// device token for both.
import { useQuery } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { type SetupChecklist, type SetupProgress, setupChecklist, setupProgress } from "./steps";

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

/** The checklist, read again on a poll and whenever the window gains focus. */
export function useSetupChecklist(): ChecklistRead {
  const local = useQuery({
    queryKey: ["desktop", "setup-facts"],
    queryFn: () => commands.setupFacts(),
    enabled: isTauri(),
    refetchInterval: (query) =>
      query.state.data?.speech_model.state === "installing" ? INSTALLING_POLL_MS : POLL_MS,
  });
  const server = useQuery({
    queryKey: ["desktop", "setup-server-facts"],
    queryFn: () => commands.setupServerFacts(),
    enabled: isTauri(),
    refetchInterval: POLL_MS,
  });
  const refetchLocal = local.refetch;
  const refetchServer = server.refetch;
  useEffect(() => {
    // System Settings changes a grant while this window stays visible, so the query's own focus
    // check misses it.
    const onFocus = () => {
      void refetchLocal();
      void refetchServer();
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
    };
  }, [refetchLocal, refetchServer]);
  if (!isTauri()) return { state: "outside_app" };
  if (local.isError) return { state: "failed", message: failureMessage(local.error) };
  if (server.isError) return { state: "failed", message: failureMessage(server.error) };
  if (local.data === undefined || server.data === undefined) return { state: "loading" };
  const checklist = setupChecklist(local.data, server.data);
  return { state: "read", checklist, progress: setupProgress(checklist) };
}
