import type { ReactNode } from "react";
import { AsyncView, Button, Segmented, Skeleton } from "@lifefs/ui";
import { IconDeviceDesktop, IconMoon, IconSun } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { type Appearance, commands, type UpdateCheck } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { filledState } from "../server/queries";
import { useOwnerSettings } from "../server/settings-queries";
import { type DesktopPreferences, useChangePreference, usePreferences } from "./preferences";
import { type PermissionNeed, PermissionNeeds, permissionStatuses } from "./permission-rows";
import { usePermissionRows } from "./permissions-query";
import type { RowStatus } from "./row-status";
import { SavedTextRow } from "./saved-text-row";
import { PreferenceSwitch } from "./preference-switch";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

/** A refused notification permission breaks the two alert switches, so it matters only when one is on. */
function notificationNeeds(preferences: DesktopPreferences): readonly PermissionNeed[] {
  const isAlertOn = preferences.notify_note_ready || preferences.remind_calendar_events;
  return [
    {
      permission: "notifications",
      purpose: "Note ready alerts and calendar reminders",
      refusedReason: "macOS hides lifefs alerts. Turn them on in System Settings.",
      importance: isAlertOn ? "required" : "optional",
    },
  ];
}

/** Every General row's status, for the pane's Needs you dot. */
export function useGeneralStatuses(): RowStatus[] {
  const preferences = usePreferences().data;
  const permissions = usePermissionRows().data;
  return preferences === undefined
    ? []
    : permissionStatuses(permissions, notificationNeeds(preferences));
}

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

function GeneralRows({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useChangePreference();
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
        <PreferenceSwitch
          preferences={preferences}
          setting="open_at_login"
          label="Open at login"
          hint="Starts lifefs in the menu bar"
        />
        <div className="flex flex-col">
          <PreferenceSwitch
            preferences={preferences}
            setting="notify_note_ready"
            label="Notify when a note is ready"
            hint="Click the notification to open the note"
          />
          <PreferenceSwitch
            preferences={preferences}
            setting="remind_calendar_events"
            label="Remind me when a calendar event starts"
            hint="Only when no recording of it runs"
          />
          <PermissionNeeds needs={notificationNeeds(preferences)} />
        </div>
      </SettingList>
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </div>
  );
}

/** Every zone the browser engine knows, so the field offers real names as the user types. */
const timeZones: readonly string[] = Intl.supportedValuesOf("timeZone");

function IdentityRows() {
  const settings = useOwnerSettings();
  return (
    <AsyncView
      state={filledState(settings)}
      loadingLabel="Loading your name and time zone"
      loading={<Skeleton className="h-24 w-full rounded-md" />}
    >
      {(owner) => (
        <SettingList label="You">
          <SavedTextRow
            field="my_name"
            title="Your name"
            subtitle="Notes show this name where your voice is."
            savedValue={owner.my_name ?? null}
            placeholder="Your name"
          />
          <SavedTextRow
            field="time_zone"
            title="Time zone"
            subtitle="Notes, this app, the menu bar and the Meet popup show times in this zone. Clear it to use the server default."
            savedValue={owner.time_zone ?? null}
            placeholder={`${owner.default_time_zone} (server default)`}
            suggestions={timeZones}
          />
        </SettingList>
      )}
    </AsyncView>
  );
}

const updateRule = "lifefs checks every hour and installs an update only when no call is live.";

function updateCheckText(check: UpdateCheck): string {
  switch (check.outcome) {
    case "off":
      return "This build does not check for updates.";
    case "busy":
      return "A check is already running.";
    case "up_to_date":
      return "lifefs is up to date.";
    case "ready":
      return `Version ${check.version} is downloaded. Pick "Install update ${check.version} and restart" in the menu bar, or quit lifefs.`;
    case "failed":
      return "The check failed. Check the network, then try again.";
  }
}

function UpdateRows() {
  const check = useMutation({ mutationFn: () => commands.checkForUpdates() });
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Updates">
        <SettingRow
          title="Check for updates"
          subtitle={check.data === undefined ? updateRule : updateCheckText(check.data)}
          control={
            <Button
              size="sm"
              variant="tinted"
              isPending={check.isPending}
              onClick={() => {
                check.mutate();
              }}
            >
              Check for updates
            </Button>
          }
        />
      </SettingList>
      <SettingError message={check.isError ? failureMessage(check.error) : null} />
    </div>
  );
}

export function GeneralPane() {
  const preferences = usePreferences();
  return (
    <div className="flex flex-col gap-4">
      <PaneHeading title="General" />
      <IdentityRows />
      <AsyncView
        state={filledState(preferences)}
        loadingLabel="Loading settings"
        loading={<Skeleton className="h-40 w-full rounded-md" />}
      >
        {(value) => <GeneralRows preferences={value} />}
      </AsyncView>
      <UpdateRows />
    </div>
  );
}
