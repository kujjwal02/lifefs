// The owner's settings and stored API keys, through TanStack Query. Each write returns the new
// view, which replaces the cached one, so a pane never copies a reply into local state.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { keys as serverKeys, useServerApi } from "./queries";
import type { ApiKeyName, SettingChange } from "./schema";

export const keys = {
  ownerSettings: ["settings", "owner"],
  apiKeys: ["settings", "api-keys"],
} as const;

export function useOwnerSettings() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.ownerSettings,
    queryFn: ({ signal }) => api.ownerSettings(null, signal),
  });
}

/** Saves one setting. A refused write rereads the settings, since a lost race changes them. */
export function useChangeSetting() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (change: SettingChange) => api.changeSetting(change),
    onSuccess: (saved, change) => {
      client.setQueryData(keys.ownerSettings, saved);
      // The server drops its runner check when the provider changes.
      if (change.field === "llm")
        void client.invalidateQueries({ queryKey: serverKeys.agentHealth });
    },
    onError: () => client.invalidateQueries({ queryKey: keys.ownerSettings }),
  });
}

export function useApiKeys() {
  const api = useServerApi();
  return useQuery({
    queryKey: keys.apiKeys,
    queryFn: ({ signal }) => api.apiKeys(null, signal),
  });
}

/**
 * Stores one key. `takeKeyText` reads the text from the input at send time, so the text is never
 * a mutation variable and React Query never caches it.
 */
export function useSetApiKey(key: ApiKeyName, takeKeyText: () => string) {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.setApiKey({ key, value: takeKeyText() }),
    onSuccess: (saved) => {
      client.setQueryData(keys.apiKeys, saved);
    },
  });
}

export function useClearApiKey(key: ApiKeyName) {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.clearApiKey({ key }),
    onSuccess: (saved) => {
      client.setQueryData(keys.apiKeys, saved);
    },
  });
}
