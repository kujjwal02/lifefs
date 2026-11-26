// The server the app uses, as it chose at launch; the choice for the next launch; the logs.
import { Button, Skeleton } from "@lifefs/ui";
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands, type ServerInUse } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { RowAnchor } from "./row-anchor";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { ServerChoiceSetting } from "./server-choice";
import { useServerChoice } from "./server-choice-query";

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
  const choice = useServerChoice();
  if (!isTauri()) {
    return (
      <SettingRow title="Server" subtitle="Open Settings in the lifefs app to see its server." />
    );
  }
  if (choice.isError) {
    return (
      <SettingRow title="Server" detail={<SettingError message={failureMessage(choice.error)} />} />
    );
  }
  if (choice.data === undefined) {
    return <SettingRow title="Server" subtitle={<Skeleton className="mt-1 h-3 w-48" />} />;
  }
  return <ServerRows server={choice.data.in_use} />;
}

function LogsRow() {
  const reveal = useMutation({ mutationFn: () => commands.revealLogsFolder() });
  return (
    <SettingRow
      title="Logs"
      subtitle="One file a day. They hold ids and states, never call content."
      control={
        <Button
          size="sm"
          disabled={!isTauri()}
          isPending={reveal.isPending}
          onClick={() => {
            reveal.mutate();
          }}
        >
          Open logs folder
        </Button>
      }
      detail={reveal.isError ? <SettingError message={failureMessage(reveal.error)} /> : undefined}
    />
  );
}

export function AdvancedPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Advanced">The server this app uses, and its logs.</PaneHeading>
      <RowAnchor row="server">
        <SettingList label="Server in use">
          <ServerSetting />
        </SettingList>
      </RowAnchor>
      <PaneHeading title="Server choice" className="mt-2">
        lifefs picks its server when it starts.
      </PaneHeading>
      <SettingList label="Server choice">
        <ServerChoiceSetting />
      </SettingList>
      <SettingList label="Logs">
        <LogsRow />
      </SettingList>
    </div>
  );
}
