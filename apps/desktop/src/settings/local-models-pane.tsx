import { AsyncView, Badge, type BadgeTone, Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { commands, type LocalModelSet, type ModelSet, type ModelSetInstall } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { CallLanguageSetting } from "./call-language";
import { modelSetKey, useLocalModelSet } from "./local-models-query";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { TranscriptionJobs } from "./transcription-jobs";

/** The row's title in plain words. Model names stay out of the pane. */
function modelSetTitle(set: ModelSet): string {
  switch (set) {
    case "speech":
      return "Speech recognition";
    case "speakers":
      return "Speaker detection";
  }
}

function installBadge(install: ModelSetInstall): {
  readonly tone: BadgeTone;
  readonly word: string;
} {
  switch (install.state) {
    case "not_installed":
      return { tone: "warning", word: "Not installed" };
    case "installing":
      return { tone: "neutral", word: "Installing" };
    case "installed":
      return { tone: "success", word: "Installed" };
    case "failed":
      return { tone: "danger", word: "Install failed" };
  }
}

/** The download as a bar and its megabytes. The bar's numbers reach assistive tech. */
function InstallProgress({
  name,
  downloadedMegabytes,
  totalMegabytes,
}: {
  readonly name: string;
  readonly downloadedMegabytes: number;
  readonly totalMegabytes: number;
}) {
  return (
    <span className="flex items-center gap-2">
      <progress
        aria-label={`${name} download`}
        value={downloadedMegabytes}
        max={totalMegabytes}
        className="h-1.5 w-40 accent-accent"
      />
      {String(downloadedMegabytes)} of {String(totalMegabytes)} MB
    </span>
  );
}

/** The subtitle: what the set is for, then its size or its install progress. */
function installDetail(title: string, model: LocalModelSet, purpose: string): ReactNode {
  const size = `${purpose} ${String(model.size_megabytes)} MB`;
  switch (model.install.state) {
    case "not_installed":
      return size;
    case "installing":
      return (
        <InstallProgress
          name={title}
          downloadedMegabytes={model.install.downloaded_megabytes}
          totalMegabytes={model.install.total_megabytes}
        />
      );
    case "installed":
      return size;
    case "failed":
      return `${size} · ${model.install.message}`;
  }
}

function canInstall(install: ModelSetInstall): boolean {
  switch (install.state) {
    case "not_installed":
      return true;
    case "installing":
      return false;
    case "installed":
      return false;
    case "failed":
      return true;
  }
}

function ModelSetRows({
  set,
  purpose,
  model,
}: {
  readonly set: ModelSet;
  readonly purpose: string;
  readonly model: LocalModelSet;
}) {
  const client = useQueryClient();
  const install = useMutation({
    mutationFn: () => commands.installLocalModels(set),
    onSuccess: () => client.invalidateQueries({ queryKey: modelSetKey(set) }),
  });
  const badge = installBadge(model.install);
  const title = modelSetTitle(set);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label={title}>
        <SettingRow
          title={
            <span className="flex items-center gap-2">
              {title}
              <Badge tone={badge.tone}>{badge.word}</Badge>
            </span>
          }
          subtitle={<span className="tabular-nums">{installDetail(title, model, purpose)}</span>}
          control={
            canInstall(model.install) ? (
              <Button
                size="sm"
                aria-label={`Install ${title.toLowerCase()}`}
                isPending={install.isPending}
                onClick={() => {
                  install.mutate();
                }}
              >
                Install
              </Button>
            ) : undefined
          }
        />
      </SettingList>
      <SettingError message={install.isError ? failureMessage(install.error) : null} />
    </div>
  );
}

/** One model set's row, from its first read to its install. */
function ModelSetSetting({ set, purpose }: { readonly set: ModelSet; readonly purpose: string }) {
  const model = useLocalModelSet(set);
  return (
    <AsyncView
      state={asyncState(model, () => false)}
      loadingLabel={`Loading ${modelSetTitle(set).toLowerCase()}`}
      loading={<Skeleton className="h-12 w-full rounded-md" />}
      empty={{ title: `No ${modelSetTitle(set).toLowerCase()}` }}
    >
      {(value) => <ModelSetRows set={set} purpose={purpose} model={value} />}
    </AsyncView>
  );
}

export function LocalModelsPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Local models">Turns call audio into text on this Mac.</PaneHeading>
      <ModelSetSetting set="speech" purpose="Writes the transcript." />
      <ModelSetSetting set="speakers" purpose="Optional. Tells the speakers of a call apart." />
      <CallLanguageSetting />
      <TranscriptionJobs />
    </div>
  );
}
