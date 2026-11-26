// Synthetic Google accounts for the `?scenario=` worlds. Emails are examples. A sign-in answers
// `waiting` twice, then signs a new account in, so the whole flow renders without Google.
import { MockError, type MockHandlers } from "@lifefs/ui/mock";
import type { ServerOperations } from "./api";
import type { GoogleAccount, OAuthClient, RecordingsKeeper, SignInState } from "./schema";

type GoogleHandlers = Pick<
  MockHandlers<ServerOperations>,
  | "googleAccounts"
  | "oauthClient"
  | "setOauthClient"
  | "startSignIn"
  | "signInState"
  | "setAccountUse"
  | "setMatchOrder"
  | "removeAccount"
  | "setRecordingsKeeper"
>;

const CALENDAR = "https://www.googleapis.com/auth/calendar.events.readonly";
const DRIVE_FILE = "https://www.googleapis.com/auth/drive.file";
const DRIVE_READONLY = "https://www.googleapis.com/auth/drive.readonly";

function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000).toISOString();
}

function populatedAccounts(): GoogleAccount[] {
  return [
    {
      email: "you@work.example",
      calendar: { health: "connection", status: { state: "healthy", since: minutesAgo(600) } },
      drive_playback: { health: "not_checked" },
      calendar_synced_at: minutesAgo(4),
      granted_scopes: [CALENDAR, DRIVE_FILE, DRIVE_READONLY],
    },
    {
      email: "you@home.example",
      calendar: { health: "needs_sign_in", problem: "revoked" },
      drive_playback: { health: "off" },
      calendar_synced_at: minutesAgo(60 * 26),
      granted_scopes: [CALENDAR],
    },
  ];
}

function signedIn(email: string): GoogleAccount {
  return {
    email,
    calendar: { health: "not_checked" },
    drive_playback: { health: "not_checked" },
    granted_scopes: [CALENDAR, DRIVE_FILE, DRIVE_READONLY],
  };
}

function missing(email: string): MockError {
  return new MockError("not_found", `No Google account is ${email}.`);
}

/** The mock's Google world, shared by its handlers. */
interface GoogleWorld {
  accounts: GoogleAccount[];
  keeper: RecordingsKeeper;
  client: OAuthClient;
  polls: number;
  hint: string | null;
}

function find(world: GoogleWorld, email: string): GoogleAccount {
  const account = world.accounts.find((listed) => listed.email === email);
  if (account === undefined) throw missing(email);
  return account;
}

type SignInHandlers = Pick<
  GoogleHandlers,
  "oauthClient" | "setOauthClient" | "startSignIn" | "signInState"
>;

function signInHandlers(world: GoogleWorld): SignInHandlers {
  return {
    oauthClient: () => world.client,
    setOauthClient: ({ clientId, clientSecret }) => {
      if (clientSecret.trim() === "") throw new MockError("invalid", "client_secret: it is blank");
      const isSame = world.client.client !== "not_set" && world.client.client_id === clientId;
      world.client = { client: "set", client_id: clientId };
      return { change: isSame ? "same_client" : "new_client" };
    },
    startSignIn: ({ loginHint }) => {
      if (world.client.client !== "set") {
        throw new MockError("conflict", "No Google OAuth client is set. Add one first.");
      }
      world.polls = 0;
      world.hint = loginHint;
      return {
        sign_in_id: crypto.randomUUID(),
        consent_url: "https://accounts.google.com/o/oauth2/v2/auth?mock=1",
      };
    },
    signInState: (): SignInState => {
      world.polls += 1;
      if (world.polls < 3) return { state: "waiting" };
      const email = world.hint ?? `new${String(world.accounts.length + 1)}@example.com`;
      world.accounts = world.accounts.some((listed) => listed.email === email)
        ? world.accounts.map((listed) => (listed.email === email ? signedIn(email) : listed))
        : [...world.accounts, signedIn(email)];
      return { state: "signed_in", email, scopes: [CALENDAR, DRIVE_FILE, DRIVE_READONLY] };
    },
  };
}

function accountHandlers(world: GoogleWorld): Omit<GoogleHandlers, keyof SignInHandlers> {
  return {
    googleAccounts: () => ({ accounts: world.accounts, recordings_keeper: world.keeper }),
    setAccountUse: ({ email, use, turn }) => {
      const account = find(world, email);
      if (
        turn === "on" &&
        use === "drive_playback" &&
        !account.granted_scopes.includes(DRIVE_READONLY)
      ) {
        return { outcome: "needs_sign_in", email, uses: [use] };
      }
      const health =
        turn === "on" ? ({ health: "not_checked" } as const) : ({ health: "off" } as const);
      world.accounts = world.accounts.map((listed) =>
        listed.email !== email
          ? listed
          : use === "calendar"
            ? { ...listed, calendar: health }
            : { ...listed, drive_playback: health },
      );
      return { outcome: "changed" };
    },
    setMatchOrder: ({ emails }) => {
      world.accounts = emails.map((email) => find(world, email));
      return null;
    },
    removeAccount: ({ email }) => {
      find(world, email);
      world.accounts = world.accounts.filter((listed) => listed.email !== email);
      if (world.keeper.keeper === "account" && world.keeper.email === email) {
        world.keeper = { keeper: "no_account" };
      }
      return { revoke: "revoked", recordings_keeper: world.keeper };
    },
    setRecordingsKeeper: (chosen) => {
      if (
        chosen.keeper === "account" &&
        !find(world, chosen.email).granted_scopes.includes(DRIVE_FILE)
      ) {
        return { outcome: "needs_sign_in", email: chosen.email, uses: ["drive_playback"] };
      }
      world.keeper = chosen;
      return { outcome: "changed" };
    },
  };
}

export function googleHandlers(isPopulated: boolean): GoogleHandlers {
  const world: GoogleWorld = {
    accounts: isPopulated ? populatedAccounts() : [],
    keeper: isPopulated
      ? { keeper: "account", email: "you@work.example" }
      : { keeper: "no_account" },
    client: isPopulated
      ? { client: "set", client_id: "1234-example.apps.googleusercontent.com" }
      : { client: "not_set" },
    polls: 0,
    hint: null,
  };
  return { ...signInHandlers(world), ...accountHandlers(world) };
}
