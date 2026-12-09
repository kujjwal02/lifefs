// The Chrome extension's row in Recording: whether it reaches the app, and how to load it. Its
// status and reason come from the same readiness Setup shows, so the two never disagree.
import { Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQuery } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands, type ExtensionInstallRoute, type ExtensionStatus } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { extensionReadiness } from "../setup/extension-readiness";
import { stepRowStatus } from "../setup/readiness";
import { type FixStep, FixSteps, shellWord } from "./fix-steps";
import type { RowStatus } from "./row-status";
import { SettingError, SettingRow } from "./rows";
import { useShownTimes } from "../shell/shown-zone";

/** The extension checks in every 15 minutes; a minute's poll shows a load soon after it happens. */
const STATUS_POLL_MS = 60_000;

function useExtensionStatus() {
  return useQuery({
    queryKey: ["desktop", "extension-status"],
    queryFn: () => commands.extensionStatus(),
    enabled: isTauri(),
    refetchInterval: STATUS_POLL_MS,
  });
}

function useInstallRoute() {
  return useQuery({
    queryKey: ["desktop", "extension-install-route"],
    queryFn: () => commands.extensionInstallRoute(),
    enabled: isTauri(),
  });
}

/** The extension row's status, for the Recording pane's Needs you dot. */
export function useExtensionStatuses(): RowStatus[] {
  const status = useExtensionStatus().data;
  const times = useShownTimes();
  const shown = status === undefined ? undefined : stepRowStatus(extensionReadiness(status, times));
  return shown === undefined ? [] : [shown];
}

/** Whether the row shows how to load the extension: it never reached the app, or it must be reloaded. */
function needsInstall(status: ExtensionStatus): boolean {
  switch (status.state) {
    case "never_seen":
    case "version_mismatch":
      return true;
    case "connected":
    case "stale":
      return false;
  }
}

const loadUnpacked: FixStep = {
  text: "Open Chrome extensions below, turn on Developer mode, choose Load unpacked and pick the folder Finder shows.",
};

function installSteps(route: ExtensionInstallRoute): readonly FixStep[] {
  switch (route.route) {
    case "unpacked":
      return [loadUnpacked];
    case "not_built":
      return [
        {
          text: "Build the extension once. Run this in Terminal.",
          command: `cd ${shellWord(route.source_folder)} && bun run build`,
        },
        loadUnpacked,
      ];
    case "no_source":
      return [
        {
          text: "This Mac has no copy of the extension. Build it from the lifefs source folder, then load it unpacked in Chrome.",
        },
      ];
    case "not_bundled":
      return [{ text: "This copy of lifefs holds no extension. Reinstall lifefs." }];
  }
}

function InstallSteps() {
  const route = useInstallRoute();
  const reveal = useMutation({ mutationFn: () => commands.revealExtensionFolder() });
  const openChrome = useMutation({ mutationFn: () => commands.openChromeExtensions() });
  if (route.isError) return <SettingError message={failureMessage(route.error)} />;
  if (route.data === undefined) return <Skeleton className="h-10 w-full rounded-sm" />;
  return (
    <div className="flex flex-col gap-2">
      <FixSteps label="Load the Chrome extension" steps={installSteps(route.data)} />
      {route.data.route === "no_source" || route.data.route === "not_bundled" ? null : (
        <div className="flex flex-wrap gap-2">
          <Button
            size="sm"
            variant="tinted"
            isPending={openChrome.isPending}
            onClick={() => {
              openChrome.mutate();
            }}
          >
            Open Chrome extensions
          </Button>
          <Button
            size="sm"
            variant="tinted"
            isPending={reveal.isPending}
            onClick={() => {
              reveal.mutate();
            }}
          >
            Show in Finder
          </Button>
        </div>
      )}
      <SettingError message={reveal.isError ? failureMessage(reveal.error) : null} />
      <SettingError message={openChrome.isError ? failureMessage(openChrome.error) : null} />
    </div>
  );
}

export function ExtensionRow() {
  const times = useShownTimes();
  const status = useExtensionStatus();
  const title = "Chrome extension";
  if (!isTauri()) {
    return <SettingRow title={title} subtitle="Open Settings in the lifefs app to see it." />;
  }
  if (status.isError) {
    return (
      <SettingRow title={title} detail={<SettingError message={failureMessage(status.error)} />} />
    );
  }
  if (status.data === undefined) {
    return <SettingRow title={title} subtitle={<Skeleton className="mt-1 h-3 w-48" />} />;
  }
  const readiness = extensionReadiness(status.data, times);
  return (
    <SettingRow
      title={title}
      status={stepRowStatus(readiness)}
      subtitle={readiness.reason}
      detail={needsInstall(status.data) ? <InstallSteps /> : undefined}
    />
  );
}
