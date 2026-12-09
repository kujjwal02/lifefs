// The replies the tray, Settings and Today read, as the generated API types name them.
import type { components } from "@lifefs/api-client";

type Schemas = components["schemas"];

/** The sources lifefs reads, as `SourceKind` serialises them (kebab-case). */
export type SourceKind = Schemas["SourceHealthView"]["source"];

type CallStatus = Schemas["CallStatus"];

/** A call that `GET /calls/live` lists: its status is never `ended`. */
export type LiveCall = Omit<Schemas["CallView"], "status"> & {
  readonly status: Exclude<CallStatus, { state: "ended" }>;
};

export type SourceConnection = Schemas["ConnectionName"];

export type SourceHealth = Schemas["SourceHealthView"];

/** The notes settings, with the folder resolved to an absolute path by the server. */
export type NotesSettings = Schemas["NotesSettingsView"];

/** The runner that writes summaries, as `AgentRunner` reports it. */
export type AgentHealth = Schemas["AgentHealthView"];

/** Why a Google grant cannot give a token. */
export type AuthProblem = Schemas["AuthProblemView"];

/** The signed-in Google accounts in calendar match order, and the one that keeps recordings. */
export type GoogleAccounts = Schemas["GoogleAccountsView"];

export type GoogleAccount = Schemas["GoogleAccountView"];

/** One use's health on one account. */
export type UseHealth = Schemas["UseHealthView"];

/** What an account is used for. Each use is a switch on the account. */
export type GoogleUse = Schemas["SignInInput"]["uses"][number];

export type UseSwitch = Schemas["UseSwitchInput"]["switch"];

/** The Drive copy of call recordings: off, or on to the account whose Drive keeps them. */
export type DriveCopyChoice = Schemas["DriveCopyChoice"];

/** The Drive copy with the keeper's Drive health. */
export type DriveCopy = Schemas["DriveCopyView"];

/** What a use or Drive copy change did: changed, or nothing until the account signs in again. */
export type AccountChange = Schemas["AccountChangeView"];

export type RemovedAccount = Schemas["RemovedAccountView"];

/** How the revoke at Google went when an account was removed. */
export type RevokeOutcome = Schemas["RevokeView"];

/** Whether the Google OAuth client is stored. Never the secret. */
export type OAuthClient = Schemas["OAuthClientView"];

export type OAuthClientChange = Schemas["OAuthClientChangeView"];

export type StartedSignIn = Schemas["StartedSignInView"];

/** One server sign-in's state, as the app polls it. */
export type SignInState = Schemas["SignInStateView"];

export type RefusalReason = Schemas["RefusalReasonView"];

/** Why the media purge kept a call's files on this Mac. */
export type PurgeKeptReason = Schemas["PurgeKeptView"]["reason"];

/** Why the last fragment release kept a call's video fragments on this Mac. */
export type FragmentsKeptReason = Schemas["FragmentsKeptView"]["reason"];

/** The last fragment release report that still stands for a call's video (decision 128). */
export type KeptFragments = Schemas["KeptFragmentsView"];

/**
 * A call whose files the last purge kept on this Mac (decision 79), or whose video fragments
 * the last fragment release kept (decision 128). `keptNotes` gives every reason.
 */
export type KeptRecording = CallMediaView;

/** One call's media record, as the server lists it. */
export type CallMediaView = Schemas["CallMediaView"];

/** Whether a call's media files are on this Mac, with the purge's reason when it kept them. */
export type CallLocalFiles = Schemas["LocalFilesView"];

/** The owner's settings the Notes, Storage and General panes edit. */
export type OwnerSettings = Schemas["OwnerSettingsView"];

/** One owner setting change, as `PATCH /settings` takes it. */
export type SettingChange = Schemas["SettingChange"];

/** Whether each stored API key is set. The reply never holds a key. */
export type ApiKeys = Schemas["ApiKeysView"];

/** The keys the server stores, by the name its routes take. */
export type ApiKeyName = keyof ApiKeys;

export type ApiKeyState = Schemas["ApiKeyState"];
