// The Google Drive rows of Settings: whether the server can copy recordings to Drive
// (decision 77), and whether the app can play recordings stored only on Drive.
import { Skeleton } from "@lifefs/ui";
import { istStamp } from "../format";
import { failureMessage } from "../server/api";
import { useDriveConnection, useDriveStreamAccess } from "../server/queries";
import type { AuthProblem, DriveConnection } from "../server/schema";
import { GoogleSignInSteps } from "./google-sign-in";
import { driveStatus, driveStreamStatus } from "./row-status";
import { SettingRow } from "./rows";

function driveProblemText(problem: AuthProblem): string {
  switch (problem) {
    case "not_signed_in":
      return "No Google account is signed in on the server.";
    case "revoked":
      return "Google access for lifefs was removed.";
    case "missing_scope":
      return "The Google sign-in does not allow Drive.";
    case "client_refused":
      return "Google refused the server's sign-in client.";
  }
}

function driveText(reply: DriveConnection): string {
  if (reply.drive === "no_keeper")
    return "No Google account keeps recordings, so calls stay on this Mac.";
  if (reply.drive === "not_checked")
    return `${reply.account} · lifefs checks Google Drive when it first copies a call.`;
  const who = `${reply.account} · `;
  const { connection } = reply;
  switch (connection.state) {
    case "healthy":
      return `${who}Calls are copied after they end.`;
    case "needs_auth":
      return `${who}${driveProblemText(connection.problem)} Sign in again to copy calls.`;
    case "degraded":
      return `${who}Copies to Drive failed ${String(connection.failures)} times since ${istStamp(connection.since)}. lifefs tries again on its own.`;
    case "paused":
      return `${who}Copies to Drive are paused.`;
  }
}

export function DriveRow() {
  const drive = useDriveConnection();
  if (drive.data === undefined) {
    return (
      <SettingRow
        title="Google Drive"
        subtitle={
          drive.isError ? failureMessage(drive.error) : <Skeleton className="mt-1 h-3 w-48" />
        }
      />
    );
  }
  const status = driveStatus(drive.data);
  return (
    <SettingRow
      title="Google Drive"
      status={status}
      subtitle={driveText(drive.data)}
      detail={status === "needs_you" ? <GoogleSignInSteps grant="google-drive" /> : undefined}
    />
  );
}

/**
 * The server answers from the scopes the last Drive sign-in recorded, so this holds across its
 * restarts. A pending or failed read shows nothing: the Drive row above already reports the server.
 */
export function DriveStreamRow() {
  const access = useDriveStreamAccess();
  if (access.data === undefined) return null;
  const status = driveStreamStatus(access.data);
  return (
    <SettingRow
      title="Drive playback"
      status={status}
      subtitle={
        status === "needs_you"
          ? "Drive needs a new sign-in to play recordings stored only on Drive."
          : "Plays recordings stored only on Drive."
      }
      detail={status === "needs_you" ? <GoogleSignInSteps grant="google-drive" /> : undefined}
    />
  );
}
