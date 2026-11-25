// Where notes go, how they are named, and the AI runner that writes their summaries.
import { Button, Skeleton } from "@lifefs/ui";
import { IconRefresh } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { istClock, shortPath } from "../format";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useAgentHealth, useNotesSettings, useSetNotesFolder } from "../server/queries";
import type { AgentHealth } from "../server/schema";
import { type FixStep, FixSteps } from "./fix-steps";
import { agentStatus, type RowStatus } from "./row-status";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

/** Every Notes row's status, for the pane's Needs you dot. */
export function useNotesStatuses(): RowStatus[] {
  const agent = useAgentHealth().data;
  return agent === undefined ? [] : [agentStatus(agent.status)];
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
    <SettingRow
      title="Notes folder"
      subtitle={
        settings.data === undefined ? (
          <Skeleton className="mt-1 h-3 w-48" />
        ) : (
          <>
            <span className="font-mono">{shortPath(settings.data.folder)}</span>
            <br />
            Each note is saved as <span className="font-mono">{settings.data.file_name}</span>
          </>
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
      detail={failure === null ? undefined : <SettingError message={failureMessage(failure)} />}
    />
  );
}

/** Why the runner is not ready, as the row's one-sentence reason. */
function agentReason(agent: AgentHealth): string {
  switch (agent.status) {
    case "ready":
    case "checking":
      return `${agent.runner} · checked ${istClock(agent.checked_at)}`;
    case "missing":
      return "Claude Code is not installed, so notes get no summary.";
    case "signed_out":
      return "Claude Code is signed out, so notes get no summary.";
    case "failing":
      return "Claude Code did not answer the last check, so notes get no summary.";
  }
}

const installClaude: FixStep = {
  text: "Install Claude Code. Run this in Terminal.",
  command: "curl -fsSL https://claude.ai/install.sh | bash",
};
const signInClaude: FixStep = {
  text: "Start Claude Code and sign in when it asks. Then choose Check.",
  command: "claude",
};

/** The steps that make the runner ready from where it stands. */
function agentSteps(status: AgentHealth["status"]): readonly FixStep[] {
  switch (status) {
    case "ready":
    case "checking":
      return [];
    case "missing":
      return [installClaude, signInClaude];
    case "signed_out":
    case "failing":
      return [signInClaude];
  }
}

function AgentRow() {
  const agent = useAgentHealth();
  const status = agent.data === undefined ? undefined : agentStatus(agent.data.status);
  const steps = agent.data === undefined ? [] : agentSteps(agent.data.status);
  return (
    <SettingRow
      title="AI for summaries"
      status={status}
      subtitle={
        agent.error === null
          ? agent.data === undefined
            ? "Checking…"
            : agentReason(agent.data)
          : failureMessage(agent.error)
      }
      control={
        <Button size="sm" isPending={agent.isFetching} onClick={() => void agent.refetch()}>
          <IconRefresh
            aria-hidden
            className={agent.isFetching ? "animate-spin motion-reduce:animate-none" : ""}
          />
          Check
        </Button>
      }
      detail={
        steps.length === 0 ? undefined : <FixSteps label="Set up Claude Code" steps={steps} />
      }
    />
  );
}

export function NotesPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Notes">
        Where notes go, and the AI that writes their summaries.
      </PaneHeading>
      <SettingList label="Notes">
        <FolderRow />
        <AgentRow />
      </SettingList>
    </div>
  );
}
