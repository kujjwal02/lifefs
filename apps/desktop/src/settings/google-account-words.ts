// The words of a Google account row: its uses, why a use needs the user, and how a removal went.
import { istDayClock } from "../format";
import type {
  AuthProblem,
  DriveCopyChoice,
  GoogleAccount,
  GoogleUse,
  RevokeOutcome,
  UseHealth,
} from "../server/schema";
import { googleUseStatus } from "./row-status";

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

/** "Calendar and Drive playback · keeps recordings · calendar read 26 Nov, 10:42 IST". */
export function accountSummary(account: GoogleAccount, isKeeper: boolean): string {
  const on = accountUses(account)
    .filter(([, health]) => health.health !== "off")
    .map(([use]) => googleUseName(use));
  const parts = [
    on.length === 0 ? "Nothing turned on" : on.join(" and "),
    isKeeper ? "keeps recordings" : null,
    account.calendar_synced_at === undefined || account.calendar_synced_at === null
      ? null
      : `calendar read ${istDayClock(account.calendar_synced_at)}`,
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
    case "client_not_set":
    case "google_failed":
      return `Removed ${email}. Google did not confirm the revoke, so remove lifefs at myaccount.google.com/connections.${kept}`;
  }
}
