import { Badge, type BadgeTone, Button, Skeleton } from "@lifefs/ui";
import { IconRefresh } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { istClock } from "../format";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useAgentHealth, useNotesSettings, useSetNotesFolder } from "../server/queries";
import type { AgentHealth } from "../server/schema";
import { SettingError, SettingList, SettingRow } from "./rows";

/** Shows a path from the home folder as `~`, the way Finder people read it. */
function shortPath(path: string): string {
  return path.replace(/^\/Users\/[^/]+/, "~");
}

function agentBadge(status: AgentHealth["status"]): {
  readonly tone: BadgeTone;
  readonly word: string;
} {
  switch (status) {
    case "ready":
      return { tone: "success", word: "Signed in" };
    case "signed_out":
      return { tone: "warning", word: "Signed out" };
    case "missing":
      return { tone: "danger", word: "Not installed" };
    case "failing":
      return { tone: "danger", word: "Not working" };
    case "checking":
      return { tone: "neutral", word: "Checking" };
  }
}

function FolderRow() {
  const settings = useNotesSettings();
  const save = useSetNotesFolder();
  const choose = useMutation({
    mutationFn: async () => {
      const picked = await commands.chooseNotesFolder(settings.data?.folder ?? null);
      if (picked !== null) await save.mutateAsync(picked);
    },
  });
  const failure = settings.error ?? choose.error;
  return (
    <>
      <SettingRow
        title="Notes folder"
        subtitle={
          settings.data === undefined ? (
            <Skeleton className="mt-1 h-3 w-48" />
          ) : (
            <span className="font-mono">{shortPath(settings.data.folder)}</span>
          )
        }
        control={
          <Button
            size="sm"
            disabled={settings.data === undefined}
            isPending={choose.isPending}
            onClick={() => {
              choose.mutate();
            }}
          >
            Change…
          </Button>
        }
      />
      <SettingRow
        title="File names"
        subtitle={
          <span className="font-mono">
            {settings.data?.file_name ?? "YYYY/MM/yyyy-mm-dd-hhmm-<title>.md"}
          </span>
        }
      />
      {failure === null ? null : (
        <div className="px-3 pb-2.5">
          <SettingError message={failureMessage(failure)} />
        </div>
      )}
    </>
  );
}

function AgentRow() {
  const agent = useAgentHealth();
  const badge = agent.data === undefined ? null : agentBadge(agent.data.status);
  return (
    <SettingRow
      title={
        <span className="flex items-center gap-2">
          AI for summaries
          {badge === null ? null : <Badge tone={badge.tone}>{badge.word}</Badge>}
        </span>
      }
      subtitle={agentSubtitle(agent.data, agent.error)}
      control={
        <Button size="sm" isPending={agent.isFetching} onClick={() => void agent.refetch()}>
          <IconRefresh
            aria-hidden
            className={agent.isFetching ? "animate-spin motion-reduce:animate-none" : ""}
          />
          Check
        </Button>
      }
    />
  );
}

function agentSubtitle(agent: AgentHealth | undefined, error: Error | null): string {
  if (error !== null) return failureMessage(error);
  if (agent === undefined) return "Checking…";
  return `${agent.runner} · checked ${istClock(agent.checked_at)}`;
}

/** Where notes go, how they are named, and the runner that writes their summaries. */
export function NotesRows() {
  return (
    <SettingList label="Notes">
      <FolderRow />
      <AgentRow />
    </SettingList>
  );
}
