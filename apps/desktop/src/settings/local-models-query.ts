import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type CallLanguage, commands, type LocalModelSet, type ModelSet } from "../gen/bindings";

const installPollMs = 1000;
const callRoutesKey = ["desktop", "local-models", "route"] as const;

export function modelSetKey(set: ModelSet) {
  return ["desktop", "local-models", set] as const;
}

export function callRouteKey(language: CallLanguage) {
  return [...callRoutesKey, language] as const;
}

/** Where one model set stands, read again every second while it installs. */
export function useLocalModelSet(set: ModelSet) {
  const client = useQueryClient();
  return useQuery({
    queryKey: modelSetKey(set),
    queryFn: async () => {
      const before = client.getQueryData<LocalModelSet>(modelSetKey(set));
      const now = await commands.localModels(set);
      // The call route reads the speech set, so an install that finishes changes it. The first
      // read needs no refresh: the route was read with the same models on disk.
      if (
        set === "speech" &&
        before !== undefined &&
        before.install.state !== "installed" &&
        now.install.state === "installed"
      ) {
        void client.invalidateQueries({ queryKey: callRoutesKey });
      }
      return now;
    },
    // The install reports progress only through this read, and only an install changes it.
    refetchInterval: (query) =>
      query.state.data?.install.state === "installing" ? installPollMs : false,
  });
}
