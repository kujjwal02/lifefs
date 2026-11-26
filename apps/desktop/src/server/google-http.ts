// The Google account operations over HTTP.
import type { ServerApi } from "./api";
import { lifefsClient, replyOf } from "./transport";

type GoogleOperations = Pick<
  ServerApi,
  | "googleAccounts"
  | "oauthClient"
  | "setOauthClient"
  | "startSignIn"
  | "signInState"
  | "setAccountUse"
  | "setMatchOrder"
  | "removeAccount"
  | "setDriveCopy"
>;

export function googleHttp(): GoogleOperations {
  return {
    googleAccounts: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/google/accounts", { signal: signal ?? null })),
    oauthClient: async (_params, signal) =>
      replyOf((await lifefsClient()).GET("/google/oauth-client", { signal: signal ?? null })),
    setOauthClient: async ({ clientId, clientSecret }) => {
      const body = { client_id: clientId, client_secret: clientSecret };
      return replyOf((await lifefsClient()).PUT("/google/oauth-client", { body }));
    },
    startSignIn: async ({ uses, scopesOnly, loginHint }) => {
      const body = { uses: [...uses], scopes_only: [...scopesOnly], login_hint: loginHint };
      return replyOf((await lifefsClient()).POST("/google/sign-ins", { body }));
    },
    signInState: async ({ signInId }, signal) => {
      const params = { path: { sign_in_id: signInId } };
      return replyOf(
        (await lifefsClient()).GET("/google/sign-ins/{sign_in_id}", {
          params,
          signal: signal ?? null,
        }),
      );
    },
    setAccountUse: async ({ email, use, turn }) => {
      const params = { path: { email, google_use: use } };
      return replyOf(
        (await lifefsClient()).PUT("/google/accounts/{email}/uses/{google_use}", {
          params,
          body: { switch: turn },
        }),
      );
    },
    setMatchOrder: async ({ emails }) => {
      const body = { emails: [...emails] };
      await replyOf((await lifefsClient()).PUT("/google/accounts/match-order", { body }));
      return null;
    },
    removeAccount: async ({ email }) => {
      const params = { path: { email } };
      return replyOf((await lifefsClient()).DELETE("/google/accounts/{email}", { params }));
    },
    setDriveCopy: async (copy) =>
      replyOf((await lifefsClient()).PUT("/google/drive-copy", { body: copy })),
  };
}
