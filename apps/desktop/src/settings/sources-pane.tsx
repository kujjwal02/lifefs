import { AsyncView, Badge, Skeleton, Switch } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { failureMessage } from "../server/api";
import {
  asyncState,
  DEVICE_PAUSE_OUTSIDE_APP,
  isDeviceSource,
  useSetSourcePaused,
  useSourcesHealth,
} from "../server/queries";
import type { SourceHealth } from "../server/schema";
import { connectionBadge, sourceName, sourcePurpose } from "../sources";
import { istClock } from "../format";
import { NotesRows } from "./notes-rows";
import { RecordingsRows } from "./recordings-rows";
import { PaneHeading, SettingCell, SettingError, SettingList } from "./rows";

/** What a pause of a device source does, so the user knows a call in progress goes on. */
function pauseScope(health: SourceHealth): string {
  if (!isDeviceSource(health.source)) return "";
  return health.connection === "paused"
    ? " · New calls are not recorded"
    : " · Turning off stops new calls; a call in progress records to its end";
}

function SourceSwitch({ health }: { readonly health: SourceHealth }) {
  const setPaused = useSetSourcePaused();
  const isOutsideApp = isDeviceSource(health.source) && !isTauri();
  const badge = connectionBadge(health.connection);
  // The field is absent or null when no pull has finished.
  const syncedAt = health.last_synced_at ?? null;
  const synced = syncedAt === null ? "" : ` · last sync ${istClock(syncedAt)}`;
  return (
    <SettingCell>
      <Switch
        label={
          <span className="flex items-center gap-2">
            {sourceName(health.source)}
            <Badge tone={badge.tone}>{badge.word}</Badge>
          </span>
        }
        // Outside the app the switch cannot act, but the source's job and sync time still hold.
        hint={`${sourcePurpose(health.source)}${synced}${
          isOutsideApp ? ` · ${DEVICE_PAUSE_OUTSIDE_APP}` : pauseScope(health)
        }`}
        checked={health.connection !== "paused"}
        disabled={isOutsideApp}
        isPending={setPaused.isPending}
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
      <PaneHeading title="Call recordings" className="mt-2" />
      <RecordingsRows />
    </div>
  );
}
