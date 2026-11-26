// The one status set of every Settings row (decision 109), and the one place each health type
// maps to it. A row shows only these words; a `needs_you` row also shows a reason and a fix.
import type { BadgeTone } from "@lifefs/ui";
import type {
  CalendarUse,
  ChosenServer,
  ExtensionStatus,
  ModelSetInstall,
  PermissionAnswer,
  PermissionKind,
} from "../gen/bindings";
import type {
  AgentHealth,
  ApiKeyState,
  GoogleAccount,
  OAuthClient,
  OwnerSettings,
  SourceConnection,
  UseHealth,
} from "../server/schema";

export type RowStatus = "on" | "needs_you" | "off" | "not_set_up" | "working";

export function rowStatusWord(status: RowStatus): string {
  switch (status) {
    case "on":
      return "On";
    case "needs_you":
      return "Needs you";
    case "off":
      return "Off";
    case "not_set_up":
      return "Not set up";
    case "working":
      return "Working";
  }
}

export function rowStatusTone(status: RowStatus): BadgeTone {
  switch (status) {
    case "on":
      return "success";
    case "needs_you":
      return "warning";
    case "off":
      return "neutral";
    case "not_set_up":
      return "neutral";
    case "working":
      return "working";
  }
}

/** A degraded source still retries on its own, so it stays On with a caption until it stops. */
export function sourceStatus(connection: SourceConnection): RowStatus {
  switch (connection) {
    case "healthy":
      return "on";
    case "degraded":
      return "on";
    case "needs_auth":
      return "needs_you";
    case "paused":
      return "off";
  }
}

/** A use that holds its scopes but has not been used yet is working: the first pull or play checks it. */
export function googleUseStatus(health: UseHealth): RowStatus {
  switch (health.health) {
    case "off":
      return "off";
    case "needs_sign_in":
      return "needs_you";
    case "not_checked":
      return "working";
    case "connection":
      return sourceStatus(health.status.state);
  }
}

/**
 * An account needs the user when any of its uses does. Otherwise it is on when any use is on,
 * working when a use is still checking, and off when every use is off.
 */
export function googleAccountStatus(account: GoogleAccount): RowStatus {
  const statuses = [googleUseStatus(account.calendar), googleUseStatus(account.drive_playback)];
  if (statuses.includes("needs_you")) return "needs_you";
  if (statuses.includes("on")) return "on";
  return statuses.includes("working") ? "working" : "off";
}

/** The Calendar use of one account, on the same scale as `googleUseStatus`. */
function calendarUseStatus(calendar: CalendarUse): RowStatus {
  switch (calendar.state) {
    case "off":
      return "off";
    case "needs_sign_in":
      return "needs_you";
    case "not_checked":
      return "working";
    case "connected":
      return sourceStatus(calendar.connection);
  }
}

/**
 * The Setup step for Google: done when any account reads its calendar, so the best account
 * decides and a second account that needs a sign-in shows in Accounts. No account is not set up.
 */
export function calendarSetupStatus(calendars: readonly CalendarUse[]): RowStatus {
  if (calendars.length === 0) return "not_set_up";
  const statuses = calendars.map(calendarUseStatus);
  if (statuses.includes("on")) return "on";
  if (statuses.includes("working")) return "working";
  return statuses.includes("needs_you") ? "needs_you" : "off";
}

/** The Add account row: not set up until one account is signed in, then it has no status. */
export function googleAccountsStatus(hasAccounts: boolean): RowStatus | undefined {
  return hasAccounts ? undefined : "not_set_up";
}

/** No sign-in starts without the client. A stored id whose secret is gone needs it again. */
export function oauthClientStatus(client: OAuthClient): RowStatus {
  switch (client.client) {
    case "set":
      return "on";
    case "secret_missing":
      return "needs_you";
    case "not_set":
      return "not_set_up";
  }
}

/** A stored remote choice whose token files went missing cannot connect. */
export function serverChoiceStatus(choice: ChosenServer): RowStatus {
  switch (choice.kind) {
    case "local":
      return "on";
    case "remote":
      return choice.tokens === "stored" ? "on" : "needs_you";
  }
}

/** Notes get no summary without a working runner, so every state short of ready needs the user. */
export function agentStatus(status: AgentHealth["status"]): RowStatus {
  switch (status) {
    case "ready":
      return "on";
    case "signed_out":
      return "needs_you";
    case "missing":
      return "needs_you";
    case "failing":
      return "needs_you";
    case "checking":
      return "working";
  }
}

/** Whether a refusal breaks something the user turned on, or only an extra they can do without. */
export type PermissionImportance = "required" | "optional";

/**
 * macOS asks once. After a refusal only System Settings changes the answer. A refusal needs the
 * user only when the feature that wants it is on; for an optional one it reads Off, so a choice
 * the user made leaves no badge or nav dot that cannot clear.
 *
 * An unread answer offers the same Grant as a question never asked. System audio is the
 * exception: macOS often cannot report it until a capture meets a refusal, so no answer counts
 * as allowed and the first call asks.
 */
export function permissionStatus(
  permission: PermissionKind,
  answer: PermissionAnswer,
  importance: PermissionImportance,
): RowStatus {
  switch (answer) {
    case "granted":
      return "on";
    case "denied":
      return importance === "required" ? "needs_you" : "off";
    case "not_determined":
      return "not_set_up";
    case "unknown":
      return permission === "system_audio" ? "on" : "not_set_up";
  }
}

export function modelInstallStatus(install: ModelSetInstall): RowStatus {
  switch (install.state) {
    case "not_installed":
      return "not_set_up";
    case "installing":
      return "working";
    case "installed":
      return "on";
    case "failed":
      return "needs_you";
  }
}

export function hasNeedsYou(statuses: readonly RowStatus[]): boolean {
  return statuses.includes("needs_you");
}

/** What the notes step runs: no AI, Claude Code, or a provider the server stores but cannot run. */
export type NotesAi = "off" | "claude-code" | "cannot_run_yet";

/** Notes get no summary until an AI that can run is chosen, so Off needs the user too. */
export function notesAiStatus(ai: NotesAi): RowStatus {
  switch (ai) {
    case "off":
      return "needs_you";
    case "claude-code":
      return "on";
    case "cannot_run_yet":
      return "needs_you";
  }
}

/** A key a feature waits on needs the user; an unused key that was never saved is just not set up. */
export function apiKeyStatus(state: ApiKeyState, isNeeded: boolean): RowStatus {
  switch (state) {
    case "set":
      return "on";
    case "unreadable":
      return "needs_you";
    case "not_set":
      return isNeeded ? "needs_you" : "not_set_up";
  }
}

/**
 * No account keeps recordings, and either the switch is on (the account went away after) or the
 * server just refused to turn it on.
 */
export function archiveNeedsAccount(owner: OwnerSettings, isRefused: boolean): boolean {
  return owner.archive_account === "not_chosen" && (owner.media_archive_enabled || isRefused);
}

export function archiveStatus(owner: OwnerSettings, isRefused: boolean): RowStatus {
  if (archiveNeedsAccount(owner, isRefused)) return "needs_you";
  return owner.media_archive_enabled ? "on" : "off";
}

/** A Chrome that was closed for a while is not a fault, so a stale extension reads Off. */
export function extensionStatus(extension: ExtensionStatus): RowStatus {
  switch (extension.state) {
    case "connected":
      return "on";
    case "never_seen":
      return "not_set_up";
    case "stale":
      return "off";
    case "version_mismatch":
      return "needs_you";
  }
}
