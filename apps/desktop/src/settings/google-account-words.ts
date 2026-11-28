// The words of a Google account row: its uses, why a use needs the user, and how a removal or a
// client change went.
import type {
  AuthProblem,
  DriveCopyChoice,
  GoogleAccount,
  GoogleUse,
  OAuthClientChange,
  RevokeOutcome,
  UseHealth,
} from "../server/schema";
import { googleUseStatus } from "./row-status";
import type { ShownTimes } from "../shown-times";

export function googleUseName(use: GoogleUse): string {
  switch (use) {
    case "calendar":
      return "Calendar";
    case "drive_playback":
      return "Drive playback";
  }
}

function problemText(use: GoogleUse, problem: AuthProblem): string {
  switch (problem) {
    case "not_signed_in":
      return `${googleUseName(use)} needs a sign-in.`;
    case "revoked":
      return `Google access for ${googleUseName(use)} was removed.`;
    case "missing_scope":
      return `The sign-in did not allow ${googleUseName(use)}.`;
    case "client_refused":
      return "Google refused the OAuth client.";
  }
}

/** The problem that keeps a use from working, or null when it has none. */
function useAuthProblem(health: UseHealth): AuthProblem | null {
  switch (health.health) {
    case "off":
    case "not_checked":
      return null;
    case "needs_sign_in":
      return health.problem;
    case "connection":
      return health.status.state === "needs_auth" ? health.status.problem : null;
  }
}

/** A refused client is fixed in the client form: signing in again sends the same client. */
export function isClientRefused(account: GoogleAccount): boolean {
  return accountUses(account).some(([, health]) => useAuthProblem(health) === "client_refused");
}

/** What fixes a use that has a problem. */
export function googleUseFix(health: UseHealth): string {
  return useAuthProblem(health) === "client_refused"
    ? "Change the OAuth client to fix it."
    : "Sign in again to fix it.";
}

/** Why a use needs a sign-in, or null when it does not. */
export function googleUseProblem(use: GoogleUse, health: UseHealth): string | null {
  switch (health.health) {
    case "off":
    case "not_checked":
      return null;
    case "needs_sign_in":
      return problemText(use, health.problem);
    case "connection":
      return health.status.state === "needs_auth" ? problemText(use, health.status.problem) : null;
  }
}

export function accountUses(account: GoogleAccount): readonly [GoogleUse, UseHealth][] {
  return [
    ["calendar", account.calendar],
    ["drive_playback", account.drive_playback],
  ];
}

/** The uses whose grant fails, which a Sign in again asks for. */
export function usesNeedingSignIn(account: GoogleAccount): GoogleUse[] {
  return accountUses(account)
    .filter(([, health]) => googleUseStatus(health) === "needs_you")
    .map(([use]) => use);
}

/** "Calendar and Drive playback · keeps recordings · calendar read 26 Nov, 10:42 UTC+05:30", in the shown zone. */
export function accountSummary(
  account: GoogleAccount,
  isKeeper: boolean,
  times: ShownTimes,
): string {
  const on = accountUses(account)
    .filter(([, health]) => health.health !== "off")
    .map(([use]) => googleUseName(use));
  const parts = [
    on.length === 0 ? "Nothing turned on" : on.join(" and "),
    isKeeper ? "keeps recordings" : null,
    account.calendar_synced_at === undefined || account.calendar_synced_at === null
      ? null
      : `calendar read ${times.dayClock(account.calendar_synced_at)}`,
  ];
  return parts.filter((part) => part !== null).join(" · ");
}

/** `copyBefore` and `copyAfter` are the Drive copy around the removal, from the list and the reply. */
export function removedText(
  email: string,
  revoke: RevokeOutcome,
  copyBefore: DriveCopyChoice,
  copyAfter: DriveCopyChoice,
): string {
  const kept =
    copyBefore.copy === "on" && copyAfter.copy === "off"
      ? " It kept recordings, so the copy to Drive is off and new recordings stay on this Mac. Choose another account in Storage."
      : "";
  switch (revoke) {
    case "revoked":
      return `Removed ${email}. Google access is revoked.${kept}`;
    case "already_invalid":
      return `Removed ${email}. Google had already ended its access.${kept}`;
    case "no_token":
      return `Removed ${email}.${kept}`;
    case "unreadable":
    case "google_failed":
      return `Removed ${email}. Google did not confirm the revoke, so remove lifefs at myaccount.google.com/connections.${kept}`;
  }
}

/** Why the sign-ins meeting-capture shares stay at Google. */
function leftAtGoogleText(count: number): string {
  const stays =
    count === 1
      ? "1 sign-in stays at Google because meeting-capture uses it too."
      : `${String(count)} sign-ins stay at Google because meeting-capture uses them too.`;
  return `${stays} meeting-capture keeps working.`;
}

function revokeText(change: NewClientChange): string {
  switch (change.revoke) {
    case "revoked":
      return "lifefs revoked its old access at Google.";
    case "already_invalid":
      return "Google had already ended lifefs's old access.";
    case "no_token":
      return "";
    case "unreadable":
    case "google_failed":
      return `Google did not confirm the revoke for ${change.unrevoked_accounts.join(", ")}. Remove lifefs for each at myaccount.google.com/connections.`;
  }
}

type NewClientChange = Extract<OAuthClientChange, { change: "new_client" }>;

/** How the revoke of a client change went, or null when the change dropped nothing. */
export function clientChangedText(change: OAuthClientChange): string | null {
  switch (change.change) {
    case "same_client":
    case "first_client":
      return null;
    case "new_client": {
      const left =
        change.left_at_google_count === 0 ? "" : leftAtGoogleText(change.left_at_google_count);
      return [
        "Client saved. Every account is signed out.",
        revokeText(change),
        left,
        "Sign in to each account again.",
      ]
        .filter((part) => part !== "")
        .join(" ");
    }
  }
}
