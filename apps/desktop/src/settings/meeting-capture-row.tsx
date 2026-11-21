// The old meeting-capture app's data folder (decision 96), a per-Mac setting the meeting purge
// reads to erase a deleted meeting's old call log.
import { Button, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { shortPath } from "../format";
import { failureMessage } from "../server/api";
import {
  type DesktopPreferences,
  useChooseMeetingCaptureFolder,
  usePreferences,
} from "./preferences";
import { SettingError, SettingRow } from "./rows";

const title = "Old meeting-capture folder";

/**
 * The old meeting-capture app's data folder (decision 96). A deleted meeting's old call log is
 * erased from it too. No default is guessed: a Mac that never ran that app leaves it unset.
 */
function MeetingCaptureRow({ preferences }: { readonly preferences: DesktopPreferences }) {
  const choose = useChooseMeetingCaptureFolder();
  const folder = preferences.meeting_capture_folder;
  return (
    <SettingRow
      title={title}
      subtitle={
        <span className="flex flex-col gap-0.5 whitespace-normal">
          {folder === null ? (
            <span>
              Not set. If this Mac ran meeting-capture, pick its data folder, so a deleted meeting's
              old call log goes too.
            </span>
          ) : (
            <span className="font-mono break-all">{shortPath(folder)}</span>
          )}
          <SettingError message={choose.isError ? failureMessage(choose.error) : null} />
        </span>
      }
      control={
        <Button
          size="sm"
          isPending={choose.isPending}
          onClick={() => {
            choose.mutate();
          }}
        >
          {folder === null ? "Choose…" : "Change…"}
        </Button>
      }
    />
  );
}

/** The folder is a setting of each Mac; a browser page has none to show or change. */
export function MeetingCaptureSlot() {
  if (!isTauri()) {
    return (
      <SettingRow
        title={title}
        subtitle={
          <span className="whitespace-normal">
            Set it in the lifefs app on the Mac that ran meeting-capture.
          </span>
        }
      />
    );
  }
  return <MeetingCaptureLoaded />;
}

function MeetingCaptureLoaded() {
  const preferences = usePreferences();
  if (preferences.data !== undefined) return <MeetingCaptureRow preferences={preferences.data} />;
  return (
    <SettingRow
      title={title}
      subtitle={
        preferences.isError ? (
          <span className="whitespace-normal">{failureMessage(preferences.error)}</span>
        ) : (
          <Skeleton className="h-4 w-56 rounded" />
        )
      }
      control={preferences.isError ? undefined : <Skeleton className="h-8 w-24 rounded-md" />}
    />
  );
}
