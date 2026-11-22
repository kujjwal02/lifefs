import { useQuery } from "@tanstack/react-query";
import { commands, type ModelSet } from "../gen/bindings";

const installPollMs = 1000;

export function modelSetKey(set: ModelSet) {
  return ["desktop", "local-models", set] as const;
}

/** Where one model set stands, read again every second while it installs. */
export function useLocalModelSet(set: ModelSet) {
  return useQuery({
    queryKey: modelSetKey(set),
    queryFn: () => commands.localModels(set),
    // The install reports progress only through this read, and only an install changes it.
    refetchInterval: (query) =>
      query.state.data?.install.state === "installing" ? installPollMs : false,
  });
}
