import { AsyncView, Badge, type BadgeTone, Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import {
  commands,
  type ModelSet,
  type SpeechModel,
  type SpeechModelInstall,
} from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { CallLanguageSetting } from "./call-language";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import { TranscriptionJobs } from "./transcription-jobs";

const installPollMs = 1000;

function modelSetKey(set: ModelSet) {
  return ["desktop", "speech-model", set] as const;
}

function useSpeechModel(set: ModelSet) {
  return useQuery({
    queryKey: modelSetKey(set),
    queryFn: () => commands.speechModel(set),
    // The install reports progress only through this read, and only an install changes it.
    refetchInterval: (query) =>
      query.state.data?.install.state === "installing" ? installPollMs : false,
  });
}

function installBadge(install: SpeechModelInstall): {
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
function installDetail(model: SpeechModel, purpose: string): ReactNode {
  const size = `${purpose} ${String(model.size_megabytes)} MB`;
  switch (model.install.state) {
    case "not_installed":
      return size;
    case "installing":
      return (
        <InstallProgress
          name={model.name}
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

function canInstall(install: SpeechModelInstall): boolean {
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
  label,
  purpose,
  model,
}: {
  readonly set: ModelSet;
  readonly label: string;
  readonly purpose: string;
  readonly model: SpeechModel;
}) {
  const client = useQueryClient();
  const install = useMutation({
    mutationFn: () => commands.installSpeechModel(set),
    onSuccess: () => client.invalidateQueries({ queryKey: modelSetKey(set) }),
  });
  const badge = installBadge(model.install);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label={label}>
        <SettingRow
          title={
            <span className="flex items-center gap-2">
              {model.name}
              <Badge tone={badge.tone}>{badge.word}</Badge>
            </span>
          }
          subtitle={
            <span className="tabular-nums">
              {installDetail(model, purpose)}
            </span>
          }
          control={
            canInstall(model.install) ? (
              <Button
                size="sm"
                aria-label={`Install ${model.name}`}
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
      <SettingError
        message={install.isError ? failureMessage(install.error) : null}
      />
    </div>
  );
}

/** One model set's row, from its first read to its install. */
function ModelSetSetting({
  set,
  label,
  purpose,
}: {
  readonly set: ModelSet;
  readonly label: string;
  readonly purpose: string;
}) {
  const model = useSpeechModel(set);
  return (
    <AsyncView
      state={asyncState(model, () => false)}
      loadingLabel={`Loading the ${label.toLowerCase()}`}
      loading={<Skeleton className="h-12 w-full rounded-md" />}
      empty={{ title: `No ${label.toLowerCase()}` }}
    >
      {(value) => (
        <ModelSetRows set={set} label={label} purpose={purpose} model={value} />
      )}
    </AsyncView>
  );
}

export function SpeechModelPane() {
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Speech model">
        Turns call audio into text on this Mac.
      </PaneHeading>
      <ModelSetSetting
        set="speech"
        label="Speech model"
        purpose="Writes the transcript."
      />
      <ModelSetSetting
        set="speakers"
        label="Speaker models"
        purpose="Optional. Tells the speakers of a call apart."
      />
      <CallLanguageSetting />
      <TranscriptionJobs />
    </div>
  );
}
