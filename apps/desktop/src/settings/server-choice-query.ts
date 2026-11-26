import { useQuery } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands } from "../gen/bindings";

export const serverChoiceKey = ["desktop", "server-choice"] as const;

/** The saved choice, the server this launch uses and when the choice takes effect. */
export function useServerChoice() {
  return useQuery({
    queryKey: serverChoiceKey,
    queryFn: () => commands.serverChoice(),
    enabled: isTauri(),
  });
}
