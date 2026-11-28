// Where a Google sign-in stands, in words, under the row that started it. A failed sign-in
// always offers Try again, which repeats the same request.
import { Button } from "@lifefs/ui";
import type { RefusalReason } from "../server/schema";
import {
  type GoogleSignIn,
  isSignInFor,
  type SignInStage,
  type SignInTarget,
} from "./google-sign-in";
import { SettingError } from "./rows";
import type { ShownTimes } from "../shown-times";
import { useShownTimes } from "../shell/shown-zone";

function refusalText(reason: RefusalReason): string {
  switch (reason) {
    case "denied":
      return "The sign-in was cancelled on Google's page.";
    case "google_error":
      return "Google stopped the sign-in with an error.";
    case "token_exchange_failed":
      return "Google did not accept the sign-in. Check that the OAuth client is a Desktop app client.";
    case "no_refresh_token":
      return "Google gave no lasting access. Remove lifefs at myaccount.google.com/connections, then try again.";
    case "email_unreadable":
      return "lifefs could not read the account's email from Google.";
    case "not_stored":
      return "The server could not save the sign-in.";
    case "client_changed":
      return "The OAuth client changed during the sign-in.";
  }
}

/** The sentence a stage shows. Idle and signed in need no Try again. */
function stageText(stage: Exclude<SignInStage, { stage: "idle" }>, times: ShownTimes): string {
  switch (stage.stage) {
    case "starting":
      return "Starting the sign-in…";
    case "waiting":
      return `Finish signing in on Google's page in your browser. lifefs waits until ${times.clock(stage.expiresAt)}.`;
    case "signed_in":
      return `Signed in as ${stage.email}.`;
    case "refused":
      return refusalText(stage.reason);
    case "expired":
      return "No answer came from Google's page before the wait ended, so the sign-in stopped.";
    case "superseded":
      return "The server no longer knows this sign-in. Start it again.";
    case "start_failed":
      return stage.message;
    case "unread":
      return `lifefs lost track of the sign-in. ${stage.message}`;
  }
}

function isFailure(stage: SignInStage): boolean {
  switch (stage.stage) {
    case "idle":
    case "starting":
    case "waiting":
    case "signed_in":
      return false;
    case "refused":
    case "expired":
    case "superseded":
    case "start_failed":
    case "unread":
      return true;
  }
}

export function SignInProgress({
  signIn,
  target,
}: {
  readonly signIn: GoogleSignIn;
  readonly target: SignInTarget;
}) {
  const times = useShownTimes();
  const { stage, request } = signIn;
  if (stage.stage === "idle" || request === null || !isSignInFor(signIn, target)) return null;
  const isFailed = isFailure(stage);
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-4">
        <p
          role={isFailed ? "alert" : "status"}
          className={
            isFailed
              ? "text-caption text-pretty text-danger"
              : "text-caption text-pretty text-muted"
          }
        >
          {stageText(stage, times)}
        </p>
        {stage.stage === "waiting" ? (
          <div className="flex shrink-0 gap-2">
            <Button size="sm" variant="quiet" onClick={signIn.cancel}>
              Cancel
            </Button>
            <Button size="sm" variant="tinted" onClick={signIn.reopen}>
              Open Google again
            </Button>
          </div>
        ) : null}
        {isFailed ? (
          <Button
            size="sm"
            variant="primary"
            onClick={() => {
              signIn.begin(request);
            }}
          >
            Try again
          </Button>
        ) : null}
      </div>
      <SettingError message={signIn.openErrorMessage} />
    </div>
  );
}
