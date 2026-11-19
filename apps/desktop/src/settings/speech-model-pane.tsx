import { AsyncView, Badge, type BadgeTone, Button, Skeleton } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type SpeechModel, type SpeechModelInstall } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const key = ["desktop", "speech-model"] as const;
const installPollMs = 1000;

function useSpeechModel() {
  return useQuery({
    queryKey: key,
    queryFn: () => commands.speechModel(),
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

function installDetail(model: SpeechModel): string {
  const size = `${String(model.size_megabytes)} MB`;
  switch (model.install.state) {
    case "not_installed":
      return size;
    case "installing":
      return `${String(model.install.downloaded_megabytes)} of ${String(model.install.total_megabytes)} MB`;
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

function SpeechModelRows({ model }: { readonly model: SpeechModel }) {
  const client = useQueryClient();
  const install = useMutation({
    mutationFn: () => commands.installSpeechModel(),
    onSuccess: () => client.invalidateQueries({ queryKey: key }),
  });
  const badge = installBadge(model.install);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Speech model">
        <SettingRow
          title={
            <span className="flex items-center gap-2">
              {model.name}
              <Badge tone={badge.tone}>{badge.word}</Badge>
            </span>
          }
          subtitle={<span className="tabular-nums">{installDetail(model)}</span>}
          control={
            canInstall(model.install) ? (
              <Button
                size="sm"
                disabled={install.isPending}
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

export function SpeechModelPane() {
  const model = useSpeechModel();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Speech model">Turns call audio into text on this Mac.</PaneHeading>
      <AsyncView
        state={asyncState(model, () => false)}
        loadingLabel="Loading the speech model"
        loading={<Skeleton className="h-12 w-full rounded-md" />}
        empty={{ title: "No speech model" }}
      >
        {(value) => <SpeechModelRows model={value} />}
      </AsyncView>
    </div>
  );
}
