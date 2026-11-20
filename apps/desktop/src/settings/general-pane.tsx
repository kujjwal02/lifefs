import type { ReactNode } from "react";
import { AsyncView, Segmented, Skeleton, Switch } from "@lifefs/ui";
import { IconDeviceDesktop, IconMoon, IconSun } from "@tabler/icons-react";
import type { Appearance, DesktopPreferences } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { useChangePreference, usePreferences } from "./preferences";
import { PaneHeading, SettingCell, SettingError, SettingList, SettingRow } from "./rows";

const appearances = [
  {
    value: "system",
    label: (
      <>
        <IconDeviceDesktop aria-hidden />
        System
      </>
    ),
  },
  {
    value: "light",
    label: (
      <>
        <IconSun aria-hidden />
        Light
      </>
    ),
  },
  {
    value: "dark",
    label: (
      <>
        <IconMoon aria-hidden />
        Dark
      </>
    ),
  },
] as const satisfies readonly { value: Appearance; label: ReactNode }[];

type SwitchSetting = "open_at_login" | "notify_note_ready" | "remind_calendar_events";

function GeneralRows({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useChangePreference();
  // Each switch waits for its own save; a second press during it would race the first.
  const isSaving = (setting: SwitchSetting) =>
    change.isPending && change.variables.setting === setting;
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="General">
        <SettingRow
          title="Appearance"
          subtitle="System follows macOS and changes with it"
          control={
            <Segmented
              label="Appearance"
              value={preferences.appearance}
              options={appearances}
              onValueChange={(appearance) => {
                change.mutate({ setting: "appearance", appearance });
              }}
            />
          }
        />
        <SettingCell>
          <Switch
            label="Open at login"
            hint="Starts lifefs in the menu bar"
            checked={preferences.open_at_login}
            isPending={isSaving("open_at_login")}
            onCheckedChange={(isOn) => {
              change.mutate({ setting: "open_at_login", isOn });
            }}
          />
        </SettingCell>
        <SettingCell>
          <Switch
            label="Notify when a note is ready"
            hint="Click the notification to open the note"
            checked={preferences.notify_note_ready}
            isPending={isSaving("notify_note_ready")}
            onCheckedChange={(isOn) => {
              change.mutate({ setting: "notify_note_ready", isOn });
            }}
          />
        </SettingCell>
        <SettingCell>
          <Switch
            label="Remind me when a calendar event starts"
            hint="Only when no recording of it runs. Needs notifications on in System Settings"
            checked={preferences.remind_calendar_events}
            isPending={isSaving("remind_calendar_events")}
            onCheckedChange={(isOn) => {
              change.mutate({ setting: "remind_calendar_events", isOn });
            }}
          />
        </SettingCell>
      </SettingList>
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </div>
  );
}

export function GeneralPane() {
  const preferences = usePreferences();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="General" />
      <AsyncView
        state={asyncState(preferences, () => false)}
        loadingLabel="Loading settings"
        loading={<Skeleton className="h-40 w-full rounded-md" />}
        empty={{ title: "No settings" }}
      >
        {(value) => <GeneralRows preferences={value} />}
      </AsyncView>
    </div>
  );
}
