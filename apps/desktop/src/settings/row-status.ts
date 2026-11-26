// The one status set of every Settings row (decision 109), and the one place each health type
// maps to it. A row shows only these words; a `needs_you` row also shows a reason and a fix.
import type { BadgeTone } from "@lifefs/ui";
import type { ModelSetInstall, PermissionAnswer } from "../gen/bindings";
import type {
  AgentHealth,
  DriveConnection,
  DriveStreamAccess,
  SourceConnection,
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

/**
 * Drive is checked at the first copy; before that the server knows nothing to report. With no
 * account that keeps recordings there is no Drive to check.
 */
export function driveStatus(reply: DriveConnection): RowStatus {
  switch (reply.drive) {
    case "no_keeper":
    case "not_checked":
      return "not_set_up";
    case "known":
      return sourceStatus(reply.connection.state);
  }
}

export function driveStreamStatus(access: DriveStreamAccess): RowStatus {
  switch (access) {
    case "granted":
      return "on";
    case "needs_sign_in":
      return "needs_you";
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

/**
 * macOS asks once. After a refusal only System Settings changes the answer, so a refusal needs
 * the user; an unread answer offers the same Grant as a question never asked.
 */
export function permissionStatus(answer: PermissionAnswer): RowStatus {
  switch (answer) {
    case "granted":
      return "on";
    case "denied":
      return "needs_you";
    case "not_determined":
      return "not_set_up";
    case "unknown":
      return "not_set_up";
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
