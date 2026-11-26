// What the desktop asks the server. The tray and Settings hold no state of their own: every row
// they show is one of these replies.
import type {
  CallTransition,
  DebugBundle,
  InspectorCall,
  JobState,
  JobTransition,
  JobView,
  Journey,
} from "./inspector-schema";
import type {
  AgentHealth,
  ApiKeyName,
  ApiKeys,
  AccountChange,
  GoogleAccounts,
  GoogleUse,
  KeptRecording,
  OAuthClient,
  OAuthClientChange,
  DriveCopyChoice,
  RemovedAccount,
  SignInState,
  StartedSignIn,
  UseSwitch,
  LiveCall,
  NotesSettings,
  OwnerSettings,
  SettingChange,
  SourceHealth,
  SourceKind,
} from "./schema";

/** Each operation's input and reply. The mock engine and the HTTP client both implement it. */
export interface ServerOperations {
  readonly liveCalls: { readonly params: null; readonly output: LiveCall[] };
  readonly sourcesHealth: { readonly params: null; readonly output: SourceHealth[] };
  readonly setSourcePaused: {
    readonly params: { readonly source: SourceKind; readonly isPaused: boolean };
    readonly output: null;
  };
  readonly retryJob: { readonly params: { readonly jobId: string }; readonly output: null };
  readonly notesSettings: { readonly params: null; readonly output: NotesSettings };
  readonly setNotesFolder: {
    readonly params: { readonly folder: string };
    readonly output: NotesSettings;
  };
  readonly ownerSettings: { readonly params: null; readonly output: OwnerSettings };
  readonly changeSetting: {
    readonly params: SettingChange;
    readonly output: OwnerSettings;
  };
  readonly apiKeys: { readonly params: null; readonly output: ApiKeys };
  /** The key text goes to the server and nowhere else; the reply holds only each key's state. */
  readonly setApiKey: {
    readonly params: { readonly key: ApiKeyName; readonly value: string };
    readonly output: ApiKeys;
  };
  readonly clearApiKey: { readonly params: { readonly key: ApiKeyName }; readonly output: ApiKeys };
  readonly agentHealth: { readonly params: null; readonly output: AgentHealth };
  readonly googleAccounts: { readonly params: null; readonly output: GoogleAccounts };
  readonly oauthClient: { readonly params: null; readonly output: OAuthClient };
  /** The secret goes to the server and nowhere else; the reply says only what the change did. */
  readonly setOauthClient: {
    readonly params: { readonly clientId: string; readonly clientSecret: string };
    readonly output: OAuthClientChange;
  };
  readonly startSignIn: {
    readonly params: {
      readonly uses: readonly GoogleUse[];
      readonly scopesOnly: readonly GoogleUse[];
      readonly loginHint: string | null;
    };
    readonly output: StartedSignIn;
  };
  readonly signInState: {
    readonly params: { readonly signInId: string };
    readonly output: SignInState;
  };
  readonly setAccountUse: {
    readonly params: { readonly email: string; readonly use: GoogleUse; readonly turn: UseSwitch };
    readonly output: AccountChange;
  };
  /** Every account's email once, first match first. */
  readonly setMatchOrder: {
    readonly params: { readonly emails: readonly string[] };
    readonly output: null;
  };
  readonly removeAccount: {
    readonly params: { readonly email: string };
    readonly output: RemovedAccount;
  };
  readonly setDriveCopy: {
    readonly params: DriveCopyChoice;
    readonly output: AccountChange;
  };
  /** The calls due for purge whose files this Mac kept, oldest first. */
  readonly keptRecordings: { readonly params: null; readonly output: KeptRecording[] };
  /** Live and recent calls, the live ones first. */
  readonly inspectorCalls: { readonly params: null; readonly output: InspectorCall[] };
  readonly callTransitions: {
    readonly params: { readonly callId: string };
    readonly output: CallTransition[];
  };
  /** Jobs, the most recently changed first. `null` lists every state. */
  readonly jobs: {
    readonly params: { readonly state: JobState | null };
    readonly output: JobView[];
  };
  readonly jobTransitions: {
    readonly params: { readonly jobId: number };
    readonly output: JobTransition[];
  };
  readonly journey: {
    readonly params: { readonly subject: string };
    readonly output: Journey;
  };
  /** Everything the inspector's debug bundle holds, in one read. */
  readonly debugBundle: { readonly params: null; readonly output: DebugBundle };
}

type OperationName = keyof ServerOperations;

/** One function per operation. A failure rejects with `ServerFailure`. */
export type ServerApi = {
  readonly [K in OperationName]: (
    params: ServerOperations[K]["params"],
    signal?: AbortSignal,
  ) => Promise<ServerOperations[K]["output"]>;
};

/** Why a call failed, in words the user can act on. */
export type FailureKind =
  | "outside_app"
  | "no_token"
  | "token_file_exposed"
  | "unreachable"
  | "refused"
  | "not_built"
  | "not_found"
  | "bad_reply";

export class ServerFailure extends Error {
  override readonly name = "ServerFailure";

  constructor(
    readonly kind: FailureKind,
    message: string,
  ) {
    super(message);
  }
}

/** The message a view shows for a failure. */
export function failureMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  // A Tauri command rejects with its `CommandError` object, which is not an `Error`.
  const message: unknown =
    typeof error === "object" && error !== null ? Reflect.get(error, "message") : undefined;
  if (typeof message === "string") return message;
  return "Something failed that lifefs does not recognise. Reopen the window to try again.";
}
