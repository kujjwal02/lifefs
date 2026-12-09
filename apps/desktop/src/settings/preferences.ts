// The per-Mac settings, through Tauri commands: they live on this Mac, not on the server.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  type Appearance,
  type CallLanguage,
  commands,
  type DesktopPreferences,
} from "../gen/bindings";

export type { DesktopPreferences };

const key = ["desktop", "preferences"] as const;

export function usePreferences() {
  return useQuery({
    queryKey: key,
    queryFn: () => commands.desktopPreferences(),
  });
}

type Change =
  | { readonly setting: "appearance"; readonly appearance: Appearance }
  | { readonly setting: "open_at_login"; readonly isOn: boolean }
  | { readonly setting: "notify_note_ready"; readonly isOn: boolean }
  | { readonly setting: "remind_calendar_events"; readonly isOn: boolean }
  | { readonly setting: "media_retention_days"; readonly days: number }
  | { readonly setting: "media_video_purge_without_drive_copy"; readonly isOn: boolean }
  | { readonly setting: "meet_hide_captions"; readonly isOn: boolean }
  | { readonly setting: "slack_auto_start_captions"; readonly isOn: boolean }
  | { readonly setting: "call_language"; readonly language: CallLanguage };

/** Saves one setting and returns the field as the app now holds it. */
async function save(change: Change): Promise<Partial<DesktopPreferences>> {
  switch (change.setting) {
    case "appearance":
      await commands.setAppearance(change.appearance);
      return { appearance: change.appearance };
    case "notify_note_ready":
      await commands.setNotifyNoteReady(change.isOn);
      return { notify_note_ready: change.isOn };
    case "remind_calendar_events":
      await commands.setRemindCalendarEvents(change.isOn);
      return { remind_calendar_events: change.isOn };
    case "media_retention_days":
      await commands.setMediaRetentionDays(change.days);
      return { media_retention_days: change.days };
    case "media_video_purge_without_drive_copy":
      await commands.setMediaVideoPurgeWithoutDriveCopy(change.isOn);
      return { media_video_purge_without_drive_copy: change.isOn };
    case "meet_hide_captions":
      await commands.setMeetHideCaptions(change.isOn);
      return { meet_hide_captions: change.isOn };
    case "slack_auto_start_captions":
      await commands.setSlackAutoStartCaptions(change.isOn);
      return { slack_auto_start_captions: change.isOn };
    case "call_language":
      await commands.setCallLanguage(change.language);
      return { call_language: change.language };
    case "open_at_login":
      // macOS may refuse; the reply is what it now reports.
      return { open_at_login: await commands.setOpenAtLogin(change.isOn) };
  }
}

export function useChangePreference() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: save,
    onSuccess: (field) => {
      // Merged into the cached value, not a copy from render, so two saves in flight both stay.
      client.setQueryData<DesktopPreferences>(key, (held) =>
        held === undefined ? held : { ...held, ...field },
      );
    },
  });
}
