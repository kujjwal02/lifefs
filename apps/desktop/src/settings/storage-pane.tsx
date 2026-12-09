// Where call recordings go after a call, how long they stay on this Mac (decision 84), and the
// calls the last removal check kept here, with why and a way to check again (decision 79). A
// call whose video fragments a release kept is listed there too (decision 128).
import { Button, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { useShownTimes } from "../shell/shown-zone";
import { hasPurgeNote, keptNoteText, keptNotes, type KeptSubject } from "../media-kept";
import { failureMessage } from "../server/api";
import { useKeptRecordings, useRetryPurge } from "../server/queries";
import type { KeptRecording } from "../server/schema";
import { DriveCopyRow, PurgeRow } from "./drive-copy-rows";
import { DriveFolderRow } from "./drive-folder-row";
import { LoadedPreferenceSwitch } from "./preference-switch";
import { type DesktopPreferences, useChangePreference, usePreferences } from "./preferences";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const presetDays = [7, 14, 30, 60, 90, 180, 365] as const;

function daysWords(days: number): string {
  return days === 365 ? "1 year" : `${String(days)} days`;
}

/** The presets, plus the stored number when the settings file holds another one. */
function retentionOptions(current: number): SelectOption<string>[] {
  const days = presetDays.some((preset) => preset === current)
    ? [...presetDays]
    : [...presetDays, current].sort((first, second) => first - second);
  return days.map((count) => ({ value: String(count), label: daysWords(count) }));
}

function RetentionControl({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useChangePreference();
  return (
    <div className="flex flex-col items-end gap-1">
      <Select
        aria-label="Keep recordings on this Mac for"
        className="w-32"
        value={String(preferences.media_retention_days)}
        options={retentionOptions(preferences.media_retention_days)}
        isPending={change.isPending}
        onValueChange={(days) => {
          change.mutate({ setting: "media_retention_days", days: Number(days) });
        }}
      />
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </div>
  );
}

const retentionText =
  "After this long, a call's files leave this Mac once Google Drive holds a copy.";

function RetentionRow() {
  // The number is a setting of each Mac, kept by the app; a browser page has none to show.
  if (!isTauri()) {
    return (
      <SettingRow
        title="Keep recordings on this Mac"
        subtitle={`${retentionText} Set it in the lifefs app on the Mac that records.`}
      />
    );
  }
  return <RetentionRowInApp />;
}

function RetentionRowInApp() {
  const preferences = usePreferences();
  return (
    <SettingRow
      title="Keep recordings on this Mac"
      subtitle={preferences.isError ? failureMessage(preferences.error) : retentionText}
      control={
        preferences.data === undefined ? (
          preferences.isError ? undefined : (
            <Skeleton className="h-8 w-32 rounded-md" />
          )
        ) : (
          <RetentionControl preferences={preferences.data} />
        )
      }
    />
  );
}

function KeptRow({ kept }: { readonly kept: KeptRecording }) {
  const times = useShownTimes();
  return (
    <SettingRow
      title={
        // A call with no stored title shows its key, the only name it has.
        <span className={kept.title === undefined ? "font-mono text-caption" : undefined}>
          {kept.title ?? kept.call_key}
          <span className="tabular-nums text-caption text-muted">
            {" "}
            · {times.stamp(kept.media_at)}
          </span>
        </span>
      }
      subtitle={keptNotes(kept, kept.kept_fragments).map((note) => (
        <span key={note.subject} className="block">
          {subjectLead(note.subject)}
          {keptNoteText(note)}{" "}
          <span className="tabular-nums">Kept {times.stamp(note.keptAt)}</span>
        </span>
      ))}
    />
  );
}

// The row's title names the recording, so only a fragments note needs its subject.
function subjectLead(subject: KeptSubject): string {
  switch (subject) {
    case "recording":
      return "";
    case "video_fragments":
      return "Video fragments: ";
  }
}

// Try again wakes the media purge only, and the fragment release keeps its own schedule, so the
// heading offers Try again only for recordings the purge kept.
function keptListText(hasPurgeRows: boolean): string {
  return hasPurgeRows
    ? "lifefs kept these files on this Mac. It checks kept recordings every six hours, and Try again checks them now. Video fragments follow the line under them."
    : "lifefs kept these video fragments on this Mac. The line under each says what happens next.";
}

function KeptList({ kept }: { readonly kept: readonly KeptRecording[] }) {
  const retry = useRetryPurge();
  const hasPurgeRows = kept.some((recording) =>
    hasPurgeNote(keptNotes(recording, recording.kept_fragments)),
  );
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-col gap-0.5">
          <h3 className="font-medium">Kept on this Mac</h3>
          <p className="text-caption text-muted">{keptListText(hasPurgeRows)}</p>
        </div>
        {hasPurgeRows && (
          <Button
            size="sm"
            variant="tinted"
            isPending={retry.isPending}
            onClick={() => {
              retry.mutate();
            }}
          >
            Try again
          </Button>
        )}
      </div>
      <SettingList label="Recordings kept on this Mac">
        {kept.map((recording) => (
          <KeptRow key={`${recording.call_key}-${recording.media_at}`} kept={recording} />
        ))}
      </SettingList>
      <p role="status" className="text-caption text-muted">
        {retry.isSuccess && hasPurgeRows
          ? "lifefs is checking the kept recordings again. The list follows."
          : ""}
      </p>
      <SettingError message={retry.isError ? failureMessage(retry.error) : null} />
    </div>
  );
}

/**
 * When Try again clears the list, the list and its focused button go. Focus then moves to a line
 * that says the list is clear, rather than falling to the page.
 */
function useClearedLanding(keptCount: number) {
  const cleared = useRef<HTMLParagraphElement>(null);
  const [isCleared, setIsCleared] = useState(false);
  // The count the last render showed, kept as state so the change is seen during render.
  const [shownCount, setShownCount] = useState(keptCount);
  if (shownCount !== keptCount) {
    setShownCount(keptCount);
    setIsCleared(shownCount > 0 && keptCount === 0);
  }
  useEffect(() => {
    if (isCleared && document.activeElement === document.body) cleared.current?.focus();
  }, [isCleared]);
  return { cleared, isCleared };
}

export function StoragePane() {
  const kept = useKeptRecordings();
  const keptCount = kept.data?.length ?? 0;
  const { cleared, isCleared } = useClearedLanding(keptCount);
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="Storage">
        Where call recordings go, and how long they stay on this Mac.
      </PaneHeading>
      <SettingList label="Call recordings">
        <DriveCopyRow />
        <DriveFolderRow />
        <PurgeRow />
        <RetentionRow />
        <LoadedPreferenceSwitch
          setting="media_video_purge_without_drive_copy"
          label="Remove video with no Drive copy"
          hint="After the days set in Keep recordings on this Mac, a call's video leaves this Mac even when Google Drive holds no copy. Its audio stays."
        />
      </SettingList>
      {kept.data !== undefined && keptCount > 0 ? <KeptList kept={kept.data} /> : null}
      {isCleared ? (
        <p ref={cleared} tabIndex={-1} className="text-caption text-muted outline-none">
          No recordings are kept on this Mac now.
        </p>
      ) : null}
      <SettingError
        message={
          kept.isError ? `The kept recordings did not load. ${failureMessage(kept.error)}` : null
        }
      />
    </div>
  );
}
