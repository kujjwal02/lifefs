// The server the app uses, as it chose at launch.
import { Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import type { ServerInUse } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { useServerInUse } from "./server-in-use";

function ServerRows({ server }: { readonly server: ServerInUse }) {
  switch (server.kind) {
    case "own":
      return (
        <>
          <SettingRow
            title="Server"
            subtitle={
              <>
                The server on this Mac, at <span className="font-mono">{server.base_url}</span>. It
                starts and stops with the app.
              </>
            }
          />
          <SettingRow
            title="Server folder"
            subtitle={<span className="font-mono break-all">{server.folder}</span>}
          />
          <SettingRow
            title="Secrets key"
            subtitle={<span className="font-mono break-all">{server.secrets_key_path}</span>}
          />
        </>
      );
    case "remote":
      return (
        <SettingRow
          title="Server"
          subtitle={
            <>
              <span className="font-mono">{server.base_url}</span>, chosen in Settings.
            </>
          }
        />
      );
    case "environment":
      return (
        <SettingRow
          title="Server"
          subtitle={
            <>
              <span className="font-mono">{server.base_url}</span>, named in{" "}
              <span className="font-mono">{server.variable}</span> when the app started.
            </>
          }
        />
      );
  }
}

function ServerSetting() {
  const server = useServerInUse();
  if (!isTauri()) {
    return (
      <SettingRow title="Server" subtitle="Open Settings in the lifefs app to see its server." />
    );
  }
  if (server.isError) {
    return (
      <SettingRow title="Server" detail={<SettingError message={failureMessage(server.error)} />} />
    );
  }
  if (server.data === undefined) {
    return <SettingRow title="Server" subtitle={<Skeleton className="mt-1 h-3 w-48" />} />;
  }
  return <ServerRows server={server.data} />;
}

export function AdvancedPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Advanced">The server this app uses.</PaneHeading>
      <SettingList label="Server">
        <ServerSetting />
      </SettingList>
    </div>
  );
}
