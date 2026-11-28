// Where notes go, how they are named, and the AI runner that writes their summaries.
import { Button, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import { IconRefresh } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { shortPath } from "../format";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useAgentHealth, useNotesSettings, useSetNotesFolder } from "../server/queries";
import type { AgentHealth, OwnerSettings } from "../server/schema";
import { useChangeSetting, useOwnerSettings } from "../server/settings-queries";
import { DeepgramKeyRow, useDeepgramStatus } from "./deepgram-key";
import { type FixStep, FixSteps } from "./fix-steps";
import { agentStatus, type NotesAi, notesAiStatus, type RowStatus } from "./row-status";
import { TemplateRow } from "./note-template-row";
import { RowAnchor } from "./row-anchor";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import type { ShownTimes } from "../shown-times";
import { useShownTimes } from "../shell/shown-zone";

function notesAiOf(llm: OwnerSettings["llm"]): NotesAi {
  switch (llm.provider ?? null) {
    case null:
      return "off";
    case "claude-code":
      return "claude-code";
    case "anthropic":
    case "openai-compatible":
      return "cannot_run_yet";
  }
}

/** Every Notes row's status, for the pane's Needs you dot. */
export function useNotesStatuses(): RowStatus[] {
  const settings = useOwnerSettings().data;
  const agent = useAgentHealth().data;
  const deepgram = useDeepgramStatus();
  const statuses: RowStatus[] = [];
  if (settings !== undefined) {
    const ai = notesAiOf(settings.llm);
    statuses.push(notesAiStatus(ai));
    if (ai === "claude-code" && agent !== undefined) statuses.push(agentStatus(agent.status));
  }
  if (deepgram !== undefined) statuses.push(deepgram);
  return statuses;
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
function agentReason(agent: AgentHealth, times: ShownTimes): string {
  switch (agent.status) {
    case "ready":
    case "checking":
      return `Claude Code · checked ${times.clock(agent.checked_at)}`;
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

// Only Claude Code has a runner today. The server stores the other providers, but a note then
// fails with "no runner yet", so the select offers Off and Claude Code alone.
const aiOptions: readonly SelectOption<NotesAi>[] = [
  { value: "off", label: "Off" },
  { value: "claude-code", label: "Claude Code" },
];

function storedProviderName(provider: "anthropic" | "openai-compatible"): string {
  switch (provider) {
    case "anthropic":
      return "Anthropic API";
    case "openai-compatible":
      return "OpenAI-compatible API";
  }
}

/** The offered choices, plus a stored provider that cannot write notes, so the select shows it. */
function aiChoices(llm: OwnerSettings["llm"]): readonly SelectOption<NotesAi>[] {
  const provider = llm.provider ?? null;
  switch (provider) {
    case null:
    case "claude-code":
      return aiOptions;
    case "anthropic":
    case "openai-compatible":
      return [
        ...aiOptions,
        { value: "cannot_run_yet", label: `${storedProviderName(provider)} (not available yet)` },
      ];
  }
}

function aiReason(ai: NotesAi): string {
  switch (ai) {
    case "off":
      return "Notes get a transcript only. Choose Claude Code to add a summary.";
    case "claude-code":
      return "Claude Code writes the summary of each call.";
    case "cannot_run_yet":
      return "This provider cannot write notes yet. Choose Claude Code.";
  }
}

function AiChoiceRow() {
  const settings = useOwnerSettings();
  const change = useChangeSetting();
  const ai = settings.data === undefined ? undefined : notesAiOf(settings.data.llm);
  const failure = settings.error ?? change.error;
  return (
    <SettingRow
      title="AI for notes"
      status={ai === undefined ? undefined : notesAiStatus(ai)}
      subtitle={ai === undefined ? "Checking…" : aiReason(ai)}
      control={
        settings.data === undefined ? (
          <Skeleton className="h-8 w-40 rounded-md" />
        ) : (
          <Select
            aria-label="AI for notes"
            className="w-44"
            value={notesAiOf(settings.data.llm)}
            options={aiChoices(settings.data.llm)}
            isPending={change.isPending}
            onValueChange={(choice) => {
              switch (choice) {
                case "off":
                  change.mutate({ field: "llm", value: { provider: "off" } });
                  return;
                case "claude-code":
                  change.mutate({ field: "llm", value: { provider: "claude-code", model: null } });
                  return;
                case "cannot_run_yet":
                  // The stored provider is already the value, so the select never reports it.
                  return;
              }
            }}
          />
        )
      }
      detail={failure === null ? undefined : <SettingError message={failureMessage(failure)} />}
    />
  );
}

function AgentRow() {
  const times = useShownTimes();
  const agent = useAgentHealth();
  const status = agent.data === undefined ? undefined : agentStatus(agent.data.status);
  const steps = agent.data === undefined ? [] : agentSteps(agent.data.status);
  return (
    <SettingRow
      title="Claude Code"
      status={status}
      subtitle={
        agent.error === null
          ? agent.data === undefined
            ? "Checking…"
            : agentReason(agent.data, times)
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
  const settings = useOwnerSettings().data;
  const isClaudeCode = settings !== undefined && notesAiOf(settings.llm) === "claude-code";
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Notes">
        Where notes go, their layout, the AI that writes their summaries, and the key for speech to
        text.
      </PaneHeading>
      <SettingList label="Notes">
        <FolderRow />
        <TemplateRow />
        <RowAnchor row="notes-ai">
          <AiChoiceRow />
        </RowAnchor>
        {isClaudeCode ? <AgentRow /> : null}
        <DeepgramKeyRow />
      </SettingList>
    </div>
  );
}
