// A switch for one per-Mac setting, kept by the app rather than the server.
import { Skeleton, Switch } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { failureMessage } from "../server/api";
import { type DesktopPreferences, useChangePreference, usePreferences } from "./preferences";
import { SettingCell, SettingError } from "./rows";

type SwitchSetting =
  | "open_at_login"
  | "notify_note_ready"
  | "remind_calendar_events"
  | "media_video_purge_without_drive_copy"
  | "meet_hide_captions"
  | "slack_auto_start_captions";

/** One switch with its own save, so a press waits for that save and no other. */
export function PreferenceSwitch({
  preferences,
  setting,
  label,
  hint,
}: {
  readonly preferences: DesktopPreferences;
  readonly setting: SwitchSetting;
  readonly label: string;
  readonly hint: string;
}) {
  const change = useChangePreference();
  return (
    <SettingCell>
      <Switch
        label={label}
        hint={hint}
        checked={preferences[setting]}
        isPending={change.isPending}
        onCheckedChange={(isOn) => {
          change.mutate({ setting, isOn });
        }}
      />
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </SettingCell>
  );
}

/**
 * The switch with its own read of the per-Mac settings, for a pane that reads none. A browser
 * page has no app to keep the setting, so it shows nothing there.
 */
export function LoadedPreferenceSwitch(props: {
  readonly setting: SwitchSetting;
  readonly label: string;
  readonly hint: string;
}) {
  if (!isTauri()) return null;
  return <LoadedPreferenceSwitchInApp {...props} />;
}

function LoadedPreferenceSwitchInApp({
  setting,
  label,
  hint,
}: {
  readonly setting: SwitchSetting;
  readonly label: string;
  readonly hint: string;
}) {
  const preferences = usePreferences();
  if (preferences.data !== undefined) {
    return (
      <PreferenceSwitch
        preferences={preferences.data}
        setting={setting}
        label={label}
        hint={hint}
      />
    );
  }
  return (
    <SettingCell>
      {preferences.isError ? (
        <SettingError message={failureMessage(preferences.error)} />
      ) : (
        <Skeleton className="h-8 w-full rounded-md" />
      )}
    </SettingCell>
  );
}
