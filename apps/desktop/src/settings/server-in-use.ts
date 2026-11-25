import { useQuery } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands } from "../gen/bindings";

/** The server the app chose at launch. It does not change while the app runs. */
export function useServerInUse() {
  return useQuery({
    queryKey: ["desktop", "server-in-use"],
    queryFn: () => commands.serverInUse(),
    enabled: isTauri(),
    staleTime: Number.POSITIVE_INFINITY,
  });
}
