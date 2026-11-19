import { AsyncView, Badge, Skeleton, Switch } from "@lifefs/ui";
import { failureMessage } from "../server/api";
import { asyncState, useSetSourcePaused, useSourcesHealth } from "../server/queries";
import type { SourceHealth } from "../server/schema";
import { connectionBadge, sourceName, sourcePurpose } from "../sources";
import { istClock } from "../format";
import { NotesRows } from "./notes-rows";
import { PaneHeading, SettingCell, SettingError, SettingList } from "./rows";

function SourceSwitch({ health }: { readonly health: SourceHealth }) {
  const setPaused = useSetSourcePaused();
  const badge = connectionBadge(health.connection);
  const synced =
    health.last_synced_at === null ? "" : ` · last sync ${istClock(health.last_synced_at)}`;
  return (
    <SettingCell>
      <Switch
        label={
          <span className="flex items-center gap-2">
            {sourceName(health.source)}
            <Badge tone={badge.tone}>{badge.word}</Badge>
          </span>
        }
        hint={`${sourcePurpose(health.source)}${synced}`}
        checked={health.connection !== "paused"}
        disabled={setPaused.isPending}
        onCheckedChange={(isOn) => {
          setPaused.mutate({ source: health.source, isPaused: !isOn });
        }}
      />
      <SettingError message={setPaused.isError ? failureMessage(setPaused.error) : null} />
    </SettingCell>
  );
}

export function SourcesPane() {
  const sources = useSourcesHealth();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Sources">Where lifefs gets your meetings from.</PaneHeading>
      <AsyncView
        state={asyncState(sources, (list) => list.length === 0)}
        loadingLabel="Loading sources"
        loading={<Skeleton className="h-36 w-full rounded-md" />}
        empty={{
          title: "No sources listed",
          children:
            "The server listed no sources. Meet and Slack huddles show here once it answers.",
        }}
      >
        {(list) => (
          <SettingList label="Sources">
            {list.map((health) => (
              <SourceSwitch key={health.source} health={health} />
            ))}
          </SettingList>
        )}
      </AsyncView>
      <PaneHeading title="Notes" className="mt-2" />
      <NotesRows />
    </div>
  );
}
