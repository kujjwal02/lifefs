// The per-Mac settings, through Tauri commands: they live on this Mac, not on the server.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type Appearance, commands, type DesktopPreferences } from "../gen/bindings";

const key = ["desktop", "preferences"] as const;

export function usePreferences() {
  return useQuery({ queryKey: key, queryFn: () => commands.desktopPreferences() });
}

type Change =
  | { readonly setting: "appearance"; readonly appearance: Appearance }
  | { readonly setting: "open_at_login"; readonly isOn: boolean }
  | { readonly setting: "notify_note_ready"; readonly isOn: boolean };

async function save(change: Change, current: DesktopPreferences): Promise<DesktopPreferences> {
  switch (change.setting) {
    case "appearance":
      await commands.setAppearance(change.appearance);
      return { ...current, appearance: change.appearance };
    case "notify_note_ready":
      await commands.setNotifyNoteReady(change.isOn);
      return { ...current, notify_note_ready: change.isOn };
    case "open_at_login":
      // macOS may refuse; the reply is what it now reports.
      return { ...current, open_at_login: await commands.setOpenAtLogin(change.isOn) };
  }
}

export function useChangePreference(current: DesktopPreferences) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (change: Change) => save(change, current),
    onSuccess: (saved) => {
      client.setQueryData(key, saved);
    },
  });
}
