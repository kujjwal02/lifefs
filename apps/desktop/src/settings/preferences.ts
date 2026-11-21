// The per-Mac settings, through Tauri commands: they live on this Mac, not on the server.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  type Appearance,
  type CallLanguage,
  commands,
  type DesktopPreferences_Serialize,
} from "../gen/bindings";

/**
 * The settings as `desktop_preferences` returns them. tauri-specta splits any struct with an
 * `Option` field into a read and a write shape; the write shape lets an unset folder be absent.
 */
export type DesktopPreferences = DesktopPreferences_Serialize;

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

/** What the owner did to the old meeting-capture folder setting. */
export type MeetingCaptureAction = "choose" | "clear";

/**
 * Picks or clears the old meeting-capture data folder; the app checks a pick before it stores it.
 * One mutation for both, so the row has one pending action and one failure.
 */
export function useMeetingCaptureFolder() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (action: MeetingCaptureAction): Promise<{ folder: string | null } | null> => {
      switch (action) {
        case "choose": {
          const folder = await commands.chooseMeetingCaptureFolder();
          // A cancel leaves the setting as it was.
          return folder === null ? null : { folder };
        }
        case "clear":
          await commands.clearMeetingCaptureFolder();
          return { folder: null };
      }
    },
    onSuccess: (saved) => {
      if (saved === null) return;
      client.setQueryData<DesktopPreferences>(key, (held) =>
        held === undefined ? held : { ...held, meeting_capture_folder: saved.folder },
      );
    },
  });
}
