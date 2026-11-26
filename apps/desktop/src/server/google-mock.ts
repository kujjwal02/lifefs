// Synthetic Google accounts for the `?scenario=` worlds. Emails are examples. A sign-in answers
// `waiting` twice, then signs a new account in, so the whole flow renders without Google.
import { MockError, type MockHandlers } from "@lifefs/ui/mock";
import type { ServerOperations } from "./api";
import type { DriveCopyChoice, GoogleAccount, GoogleUse, OAuthClient, SignInState } from "./schema";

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
  | "setDriveCopy"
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
      can_keep_recordings: true,
      shares_grant_with_meeting_capture: true,
    },
    {
      email: "you@home.example",
      calendar: { health: "needs_sign_in", problem: "revoked" },
      drive_playback: { health: "off" },
      calendar_synced_at: minutesAgo(60 * 26),
      can_keep_recordings: false,
      shares_grant_with_meeting_capture: false,
    },
  ];
}

function signedIn(email: string): GoogleAccount {
  return {
    email,
    calendar: { health: "not_checked" },
    drive_playback: { health: "not_checked" },
    can_keep_recordings: true,
    shares_grant_with_meeting_capture: false,
  };
}

function populatedScopes(): Map<string, readonly string[]> {
  return new Map([
    ["you@work.example", [CALENDAR, DRIVE_FILE, DRIVE_READONLY]],
    ["you@home.example", [CALENDAR]],
  ]);
}

/** The scopes a use needs, as the server's `required_scopes` lists them. */
function requiredScopes(use: GoogleUse): readonly string[] {
  switch (use) {
    case "calendar":
      return [CALENDAR];
    case "drive_playback":
      return [DRIVE_FILE, DRIVE_READONLY];
  }
}

function holdsScopes(world: GoogleWorld, email: string, needed: readonly string[]): boolean {
  const held = world.scopes.get(email) ?? [];
  return needed.every((scope) => held.includes(scope));
}

function missing(email: string): MockError {
  return new MockError("not_found", `No Google account is ${email}.`);
}

/** The mock's Google world, shared by its handlers. */
interface GoogleWorld {
  accounts: GoogleAccount[];
  /** The scopes each account's grant holds, by email, as the server's grant rows keep them. */
  scopes: Map<string, readonly string[]>;
  driveCopy: DriveCopyChoice;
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
      const before = world.client;
      world.client = { client: "set", client_id: clientId };
      if (before.client === "not_set") return { change: "first_client" };
      if (before.client_id === clientId) return { change: "same_client" };
      const shared = world.accounts.filter((account) => account.shares_grant_with_meeting_capture);
      return {
        change: "new_client",
        revoke: "revoked",
        unrevoked_accounts: [],
        left_at_google_count: shared.length,
      };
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
        expires_at: new Date(Date.now() + 5 * 60_000).toISOString(),
      };
    },
    signInState: (): SignInState => {
      world.polls += 1;
      if (world.polls < 3) return { state: "waiting" };
      const email = world.hint ?? `new${String(world.accounts.length + 1)}@example.com`;
      const scopes = [CALENDAR, DRIVE_FILE, DRIVE_READONLY];
      world.scopes.set(email, scopes);
      world.accounts = world.accounts.some((listed) => listed.email === email)
        ? world.accounts.map((listed) => (listed.email === email ? signedIn(email) : listed))
        : [...world.accounts, signedIn(email)];
      return { state: "signed_in", email, scopes };
    },
  };
}

function accountHandlers(world: GoogleWorld): Omit<GoogleHandlers, keyof SignInHandlers> {
  return {
    googleAccounts: () => ({
      accounts: world.accounts,
      drive_copy:
        world.driveCopy.copy === "on"
          ? { ...world.driveCopy, drive: { health: "not_checked" } }
          : world.driveCopy,
    }),
    setAccountUse: ({ email, use, turn }) => {
      find(world, email);
      if (turn === "on" && !holdsScopes(world, email, requiredScopes(use))) {
        return { outcome: "needs_sign_in", email, uses: [use], scopes_only: [] };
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
      world.scopes.delete(email);
      if (world.driveCopy.copy === "on" && world.driveCopy.keeper === email) {
        world.driveCopy = { copy: "off" };
      }
      return { revoke: "revoked", drive_copy: world.driveCopy };
    },
    setDriveCopy: (chosen) => {
      if (chosen.copy === "on" && !find(world, chosen.keeper).can_keep_recordings) {
        return {
          outcome: "needs_sign_in",
          email: chosen.keeper,
          uses: [],
          scopes_only: ["drive_playback"],
        };
      }
      world.driveCopy = chosen;
      return { outcome: "changed" };
    },
  };
}

export function googleHandlers(isPopulated: boolean): GoogleHandlers {
  const world: GoogleWorld = {
    accounts: isPopulated ? populatedAccounts() : [],
    scopes: isPopulated ? populatedScopes() : new Map<string, readonly string[]>(),
    driveCopy: isPopulated ? { copy: "on", keeper: "you@work.example" } : { copy: "off" },
    client: isPopulated
      ? { client: "set", client_id: "1234-example.apps.googleusercontent.com" }
      : { client: "not_set" },
    polls: 0,
    hint: null,
  };
  return { ...signInHandlers(world), ...accountHandlers(world) };
}
