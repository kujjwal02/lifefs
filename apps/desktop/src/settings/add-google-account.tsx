// The Add Google account row, and the stored OAuth client with a way to change it.
import { Button } from "@lifefs/ui";
import type { OAuthClient } from "../server/schema";
import { allUses, type GoogleSignIn, isSignInFor } from "./google-sign-in";
import { googleAccountsStatus } from "./row-status";
import { SettingRow } from "./rows";
import { SignInProgress } from "./sign-in-progress";

export function AddAccountRow({
  hasAccounts,
  signIn,
}: {
  readonly hasAccounts: boolean;
  readonly signIn: GoogleSignIn;
}) {
  const { canSignIn } = signIn;
  const isElsewhere = canSignIn.kind === "server_elsewhere";
  const isStarting = signIn.stage.stage === "starting" || signIn.stage.stage === "waiting";
  // Another account's sign-in holds the one server waiter; say so rather than spin here.
  const isOtherBusy = isStarting && !isSignInFor(signIn, { kind: "new" });
  return (
    <SettingRow
      title="Add Google account"
      status={googleAccountsStatus(hasAccounts)}
      subtitle={
        isElsewhere
          ? canSignIn.reason
          : isOtherBusy
            ? "Another sign-in is open. Finish or cancel it first."
            : "Google opens in your browser. lifefs asks for Calendar and Drive; untick what you do not want."
      }
      control={
        <Button
          size="sm"
          variant={hasAccounts ? "secondary" : "primary"}
          disabled={isElsewhere || isOtherBusy}
          isPending={isStarting && !isOtherBusy}
          onClick={() => {
            signIn.begin({ target: { kind: "new" }, uses: allUses, scopesOnly: [] });
          }}
        >
          {hasAccounts ? "Add another" : "Add account"}
        </Button>
      }
      detail={<SignInProgress signIn={signIn} target={{ kind: "new" }} />}
    />
  );
}

export function ClientRow({
  client,
  isChanging,
  onChange,
}: {
  readonly client: Extract<OAuthClient, { client: "set" }>;
  readonly isChanging: boolean;
  readonly onChange: () => void;
}) {
  return (
    <SettingRow
      title="Google OAuth client"
      subtitle={<span className="break-all font-mono">{client.client_id}</span>}
      control={
        <Button size="sm" variant="tinted" aria-expanded={isChanging} onClick={onChange}>
          {isChanging ? "Keep this client" : "Change"}
        </Button>
      }
    />
  );
}
