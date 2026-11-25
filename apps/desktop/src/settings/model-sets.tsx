// The speech and speaker model sets on this Mac, each with its install.
import { AsyncView, Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { commands, type LocalModelSet, type ModelSet, type ModelSetInstall } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { filledState } from "../server/queries";
import { modelSetKey, useLocalModelSet } from "./local-models-query";
import { modelInstallStatus, type RowStatus } from "./row-status";
import { SettingError, SettingList, SettingRow } from "./rows";

/** The row's title in plain words. Model names stay out of the pane. */
function modelSetTitle(set: ModelSet): string {
  switch (set) {
    case "speech":
      return "Speech recognition";
    case "speakers":
      return "Speaker detection";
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
  const title = modelSetTitle(set);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label={title}>
        <SettingRow
          title={title}
          status={modelInstallStatus(model.install)}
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
                {model.install.state === "failed" ? "Install again" : "Install"}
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
/** The statuses of both model sets, for the Recording pane's Needs you dot. */
export function useModelStatuses(): RowStatus[] {
  const speech = useLocalModelSet("speech").data;
  const speakers = useLocalModelSet("speakers").data;
  return [speech, speakers].flatMap((model) =>
    model === undefined ? [] : [modelInstallStatus(model.install)],
  );
}

export function ModelSetSetting({
  set,
  purpose,
}: {
  readonly set: ModelSet;
  readonly purpose: string;
}) {
  const model = useLocalModelSet(set);
  return (
    <AsyncView
      state={filledState(model)}
      loadingLabel={`Loading ${modelSetTitle(set).toLowerCase()}`}
      loading={<Skeleton className="h-12 w-full rounded-md" />}
    >
      {(value) => <ModelSetRows set={set} purpose={purpose} model={value} />}
    </AsyncView>
  );
}
