// The Google Drive rows of Settings: whether the server can copy recordings to Drive
// (decision 77), and whether the app can play recordings stored only on Drive.
import { Badge, type BadgeTone, Skeleton } from "@lifefs/ui";
import type { ReactNode } from "react";
import { istStamp } from "../format";
import { failureMessage } from "../server/api";
import { useDriveConnection, useDriveStreamAccess } from "../server/queries";
import type { AuthProblem, DriveConnection, DriveStreamAccess } from "../server/schema";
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

const signInText = (
  <>
    Sign in again with{" "}
    <span className="font-mono">
      lifefs sources sign-in google-drive --secrets-key &lt;file&gt;
    </span>
    .
  </>
);

interface DriveView {
  readonly tone: BadgeTone;
  readonly word: string;
  readonly text: ReactNode;
}

function driveView(reply: DriveConnection): DriveView {
  if (reply.drive === "no_keeper") {
    return {
      tone: "neutral",
      word: "No account",
      text: "No Google account keeps recordings, so calls stay on this Mac.",
    };
  }
  if (reply.drive === "not_checked") {
    return {
      tone: "neutral",
      word: "Not checked",
      text: `${reply.account} · lifefs checks Google Drive when it first copies a call.`,
    };
  }
  const who = `${reply.account} · `;
  const { connection } = reply;
  switch (connection.state) {
    case "healthy":
      return { tone: "success", word: "Connected", text: `${who}Calls are copied after they end.` };
    case "needs_auth":
      return {
        tone: "warning",
        word: "Sign in needed",
        text: (
          <>
            {who}
            {driveProblemText(connection.problem)} {signInText}
          </>
        ),
      };
    case "degraded":
      return {
        tone: "warning",
        word: "Degraded",
        text: `${who}Copies to Drive failed ${String(connection.failures)} times since ${istStamp(connection.since)}. lifefs tries again on its own.`,
      };
    case "paused":
      return { tone: "neutral", word: "Paused", text: `${who}Copies to Drive are paused.` };
  }
}

export function DriveRow() {
  const drive = useDriveConnection();
  if (drive.data === undefined) {
    return (
      <SettingRow
        title="Google Drive"
        subtitle={
          drive.isError ? (
            <span className="whitespace-normal">{failureMessage(drive.error)}</span>
          ) : (
            <Skeleton className="mt-1 h-3 w-48" />
          )
        }
      />
    );
  }
  const view = driveView(drive.data);
  return (
    <SettingRow
      title="Google Drive"
      // The row truncates subtitles; how to reconnect has to stay whole.
      subtitle={<span className="whitespace-normal">{view.text}</span>}
      control={<Badge tone={view.tone}>{view.word}</Badge>}
    />
  );
}

/**
 * Only a missing grant needs the owner; a granted one adds nothing to the Drive row. The server
 * answers from the scopes the last Drive sign-in recorded, so this holds across its restarts.
 */
function streamView(access: DriveStreamAccess): DriveView | null {
  switch (access) {
    case "granted":
      return null;
    case "needs_sign_in":
      return {
        tone: "warning",
        word: "Sign in needed",
        text: <>Drive needs a new sign-in to play recordings stored only on Drive. {signInText}</>,
      };
  }
}

export function DriveStreamRow() {
  const access = useDriveStreamAccess();
  // A pending or failed read shows nothing: the Drive row above already reports the server.
  const view = access.data === undefined ? null : streamView(access.data);
  if (view === null) return null;
  return (
    <SettingRow
      title="Drive playback"
      subtitle={<span className="whitespace-normal">{view.text}</span>}
      control={<Badge tone={view.tone}>{view.word}</Badge>}
    />
  );
}
