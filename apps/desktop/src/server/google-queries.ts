// The Google accounts and OAuth client, through TanStack Query. A write rereads every view it
// changes: the accounts list (it holds the Drive copy, which removing the keeper turns off), the
// owner settings, the sources and the Setup checklist.
import { type QueryClient, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { setupKeys } from "../setup/query";
import { keys as serverKeys, useServerApi } from "./queries";
import { keys as settingsKeys } from "./settings-queries";
import type { DriveCopyChoice, GoogleUse, UseSwitch } from "./schema";

const googleKeys = {
  accounts: ["google", "accounts"],
  oauthClient: ["google", "oauth-client"],
} as const;

/** Health changes after each pull, so an open pane rereads it. */
const ACCOUNTS_POLL_MS = 10_000;

/** Every view a Google change can alter. */
export function rereadGoogleViews(client: QueryClient): void {
  void client.invalidateQueries({ queryKey: googleKeys.accounts });
  void client.invalidateQueries({ queryKey: settingsKeys.ownerSettings });
  void client.invalidateQueries({ queryKey: serverKeys.sourcesHealth });
  void client.invalidateQueries({ queryKey: setupKeys.serverFacts });
}

export function useGoogleAccounts() {
  const api = useServerApi();
  return useQuery({
    queryKey: googleKeys.accounts,
    queryFn: ({ signal }) => api.googleAccounts(null, signal),
    refetchInterval: ACCOUNTS_POLL_MS,
  });
}

export function useOauthClient() {
  const api = useServerApi();
  return useQuery({
    queryKey: googleKeys.oauthClient,
    queryFn: ({ signal }) => api.oauthClient(null, signal),
  });
}

/** What the OAuth client form reads from its inputs when it sends. */
export interface ClientFields {
  readonly clientId: string;
  readonly clientSecret: string;
}

/**
 * Stores the OAuth client. `takeFields` reads both inputs at send time, so the secret is never a
 * mutation variable, React state or cached query data.
 */
export function useSetOauthClient(takeFields: () => ClientFields) {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.setOauthClient(takeFields()),
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: googleKeys.oauthClient });
      rereadGoogleViews(client);
    },
  });
}

export interface UseChange {
  readonly email: string;
  readonly use: GoogleUse;
  readonly turn: UseSwitch;
}

export function useSetAccountUse() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (change: UseChange) => api.setAccountUse(change),
    onSettled: () => {
      rereadGoogleViews(client);
    },
  });
}

export function useSetMatchOrder() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (emails: readonly string[]) => api.setMatchOrder({ emails }),
    onSettled: () => {
      rereadGoogleViews(client);
    },
  });
}

/** An account to remove, and the Drive copy before, so the reply can say whether it turned off. */
export interface Removal {
  readonly email: string;
  readonly copyBefore: DriveCopyChoice;
}

export function useRemoveAccount() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (removal: Removal) => api.removeAccount({ email: removal.email }),
    onSettled: () => {
      rereadGoogleViews(client);
    },
  });
}

export function useSetDriveCopy() {
  const api = useServerApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (copy: DriveCopyChoice) => api.setDriveCopy(copy),
    onSettled: () => {
      rereadGoogleViews(client);
    },
  });
}
