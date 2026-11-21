// The old meeting-capture app's data folder (decision 96), a per-Mac setting the meeting purge
// reads to erase a deleted meeting's old call log.
import { Button, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { useRef } from "react";
import { shortPath } from "../format";
import { failureMessage } from "../server/api";
import { type DesktopPreferences, useMeetingCaptureFolder, usePreferences } from "./preferences";
import { SettingError, SettingRow } from "./rows";

const title = "Old meeting-capture folder";

/**
 * The old meeting-capture app's data folder (decision 96). A deleted meeting's old call log is
 * erased from it too. No default is guessed: a Mac that never ran that app leaves it unset.
 */
function MeetingCaptureRow({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useMeetingCaptureFolder();
  const chooseButton = useRef<HTMLButtonElement>(null);
  const folder = preferences.meeting_capture_folder;
  const pending = change.isPending ? change.variables : null;
  return (
    // One list item, so the list's divider does not cut the error from its row.
    <div>
      <SettingRow
        title={title}
        subtitle={<FolderShown folder={folder} />}
        control={
          <>
            {folder === null ? null : (
              <Button
                size="sm"
                variant="quiet"
                aria-label="Clear the old meeting-capture folder"
                isPending={pending === "clear"}
                aria-disabled={pending === "choose"}
                onClick={() => {
                  if (change.isPending) return;
                  // Clear leaves the row once it works, so focus moves to the button that remains.
                  change.mutate("clear", { onSuccess: () => chooseButton.current?.focus() });
                }}
              >
                Clear
              </Button>
            )}
            <Button
              ref={chooseButton}
              size="sm"
              isPending={pending === "choose"}
              aria-disabled={pending === "clear"}
              onClick={() => {
                if (change.isPending) return;
                change.mutate("choose");
              }}
            >
              {folder === null ? "Choose…" : "Change…"}
            </Button>
          </>
        }
      />
      {change.isError ? (
        <div className="px-3 pb-2.5">
          <SettingError message={failureMessage(change.error)} />
        </div>
      ) : null}
    </div>
  );
}

/** The chosen folder, or what setting it is for. */
function FolderShown({ folder }: { readonly folder: string | null }) {
  if (folder === null) {
    return (
      <span className="whitespace-normal">
        Not set. If this Mac ran meeting-capture, pick its data folder, so a deleted meeting's old
        call log goes too.
      </span>
    );
  }
  return <span className="font-mono break-all whitespace-normal">{shortPath(folder)}</span>;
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
