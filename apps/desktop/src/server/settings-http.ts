// The owner settings and API key operations over HTTP.
import type { ServerApi } from "./api";
import { lifefsClient, replyOf } from "./transport";

type SettingsOperations = Pick<
  ServerApi,
  "ownerSettings" | "changeSetting" | "apiKeys" | "setApiKey" | "clearApiKey"
>;

export function settingsHttp(): SettingsOperations {
  return {
    ownerSettings: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/settings", { signal: signal ?? null })),
    changeSetting: async (change) =>
      replyOf((await lifefsClient()).PATCH("/settings", { body: change })),
    apiKeys: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/settings/api-keys", { signal: signal ?? null })),
    setApiKey: async ({ key, value }) => {
      const params = { path: { api_key: key } };
      return replyOf(
        (await lifefsClient()).PUT("/settings/api-keys/{api_key}", { params, body: { value } }),
      );
    },
    clearApiKey: async ({ key }) => {
      const params = { path: { api_key: key } };
      return replyOf((await lifefsClient()).DELETE("/settings/api-keys/{api_key}", { params }));
    },
  };
}
