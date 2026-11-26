// The Add Google account row, and the stored OAuth client with a way to change it.
import { Button } from "@lifefs/ui";
import type { ServerInUse } from "../gen/bindings";
import type { OAuthClient } from "../server/schema";
import { allUses, type GoogleSignIn } from "./google-sign-in";
import { SettingRow } from "./rows";
import { useServerChoice } from "./server-choice-query";
import { SignInProgress } from "./sign-in-progress";

const loopbackHosts = new Set(["127.0.0.1", "localhost", "[::1]"]);

/**
 * Google sends the browser back to the server's own machine, so a server on another machine
 * cannot finish a sign-in started here.
 */
function isServerOnThisMac(server: ServerInUse): boolean {
  switch (server.kind) {
    case "own":
      return true;
    case "remote":
    case "environment":
      return URL.canParse(server.base_url) && loopbackHosts.has(new URL(server.base_url).hostname);
  }
}

export function AddAccountRow({
  hasAccounts,
  signIn,
}: {
  readonly hasAccounts: boolean;
  readonly signIn: GoogleSignIn;
}) {
  const server = useServerChoice().data?.in_use;
  const isElsewhere = server !== undefined && !isServerOnThisMac(server);
  const isBusy = signIn.stage.stage === "starting" || signIn.stage.stage === "waiting";
  return (
    <SettingRow
      title="Add Google account"
      status={hasAccounts ? undefined : "not_set_up"}
      subtitle={
        isElsewhere
          ? "Your server runs on another machine. Google returns each sign-in to that machine, so add accounts from the Mac it runs on."
          : "Google opens in your browser. lifefs asks for Calendar and Drive; untick what you do not want."
      }
      control={
        <Button
          size="sm"
          variant={hasAccounts ? "secondary" : "primary"}
          disabled={isElsewhere}
          isPending={isBusy}
          onClick={() => {
            signIn.begin({ target: { kind: "new" }, uses: allUses });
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
