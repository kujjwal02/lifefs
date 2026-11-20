// Where call recordings go after a call: how long they stay on this Mac (decision 84), whether
// the server can copy them to Google Drive (decision 77), and the calls the last removal check
// kept here, with why and a way to check again (decision 79).
import { Badge, type BadgeTone, Button, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { istStamp } from "../format";
import type { DesktopPreferences } from "../gen/bindings";
import { keptReasonText } from "../media-kept";
import { failureMessage } from "../server/api";
import { useDriveConnection, useKeptRecordings, useRetryPurge } from "../server/queries";
import type { AuthProblem, DriveConnection, KeptRecording } from "../server/schema";
import { useChangePreference, usePreferences } from "./preferences";
import { SettingError, SettingList, SettingRow } from "./rows";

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
        subtitle={
          <span className="whitespace-normal">
            {retentionText} Set it in the lifefs app on the Mac that records.
          </span>
        }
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
      subtitle={
        <span className="whitespace-normal">
          {preferences.isError ? failureMessage(preferences.error) : retentionText}
        </span>
      }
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

function driveProblemText(problem: AuthProblem): string {
  switch (problem) {
    case "not_signed_in":
      return "No Google account is signed in on the server.";
    case "revoked":
      return "Google access for lifefs was removed.";
    case "missing_scope":
      return "The Google sign-in does not allow Drive.";
    case "client_refused":
      return "Google refused the server's sign-in client.";
  }
}

/** No lifefs screen signs in with the Drive scope, so the owner stores a token on the server. */
const reconnectText = (
  <>
    To reconnect, store a new Drive refresh token on the server with{" "}
    <code className="font-mono text-ink">lifefs secrets set</code>.
  </>
);

function driveView(reply: DriveConnection): {
  readonly tone: BadgeTone;
  readonly word: string;
  readonly text: ReactNode;
} {
  if (reply.drive === "not_checked") {
    return {
      tone: "neutral",
      word: "Not checked",
      text: "lifefs checks Google Drive when it first copies a call.",
    };
  }
  const account = reply.account ?? null;
  const who = account === null ? "" : `${account} · `;
  const { connection } = reply;
  switch (connection.state) {
    case "healthy":
      return { tone: "success", word: "Connected", text: `${who}Calls are copied after they end.` };
    case "needs_auth":
      return {
        tone: "warning",
        word: "Sign in needed",
        text: (
          <>
            {who}
            {driveProblemText(connection.problem)} {reconnectText}
          </>
        ),
      };
    case "degraded":
      return {
        tone: "warning",
        word: "Degraded",
        text: `${who}Copies to Drive failed ${String(connection.failures)} times since ${istStamp(connection.since)}. lifefs tries again on its own.`,
      };
    case "paused":
      return { tone: "neutral", word: "Paused", text: `${who}Copies to Drive are paused.` };
  }
}

function DriveRow() {
  const drive = useDriveConnection();
  if (drive.data === undefined) {
    return (
      <SettingRow
        title="Google Drive"
        subtitle={
          drive.isError ? (
            <span className="whitespace-normal">{failureMessage(drive.error)}</span>
          ) : (
            <Skeleton className="mt-1 h-3 w-48" />
          )
        }
      />
    );
  }
  const view = driveView(drive.data);
  return (
    <SettingRow
      title="Google Drive"
      // The row truncates subtitles; how to reconnect has to stay whole.
      subtitle={<span className="whitespace-normal">{view.text}</span>}
      control={<Badge tone={view.tone}>{view.word}</Badge>}
    />
  );
}

function KeptRow({ kept }: { readonly kept: KeptRecording }) {
  return (
    <SettingRow
      title={
        <span className="font-mono text-caption">
          {kept.call_key}
          <span className="tabular-nums"> · {istStamp(kept.media_at)}</span>
        </span>
      }
      subtitle={
        <span className="whitespace-normal">
          {keptReasonText(kept.reason)}{" "}
          <span className="tabular-nums">Kept {istStamp(kept.kept_at)}</span>
        </span>
      }
    />
  );
}

function KeptList({ kept }: { readonly kept: readonly KeptRecording[] }) {
  const retry = useRetryPurge();
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-end justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <h3 className="font-medium">Kept on this Mac</h3>
          <p className="text-caption text-muted">
            The last removal check kept these recordings. lifefs checks again every six hours; Try
            again checks now.
          </p>
        </div>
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
      </div>
      <SettingList label="Recordings kept on this Mac">
        {kept.map((recording) => (
          <KeptRow key={`${recording.call_key}-${recording.media_at}`} kept={recording} />
        ))}
      </SettingList>
      <p role="status" className="text-caption text-muted">
        {retry.isSuccess ? "lifefs is checking these recordings again. The list follows." : ""}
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

export function RecordingsRows() {
  const kept = useKeptRecordings();
  const keptCount = kept.data?.length ?? 0;
  const { cleared, isCleared } = useClearedLanding(keptCount);
  return (
    <div className="flex flex-col gap-3">
      <SettingList label="Call recordings">
        <RetentionRow />
        <DriveRow />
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
