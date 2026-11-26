// The Terminal steps that sign Google in for Calendar or Drive, with the app's real paths filled
// in. The app has no sign-in of its own yet; the CLI runs the browser sign-in.
import { Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import type { ServerInUse } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { type FixStep, FixSteps } from "./fix-steps";
import { SettingError } from "./rows";
import { useServerChoice } from "./server-choice-query";

/** What a sign-in grants: the calendar source, or the Drive archive and playback. */
export type GoogleGrant = "google-calendar" | "google-drive";

function grantName(grant: GoogleGrant): string {
  switch (grant) {
    case "google-calendar":
      return "Google Calendar";
    case "google-drive":
      return "Google Drive";
  }
}

/** `text` as one single-quoted shell word. */
function shellWord(text: string): string {
  return `'${text.replaceAll("'", `'\\''`)}'`;
}

const buildCli: FixStep = {
  text: "The lifefs command line tool is not part of the app. Build it once, from the lifefs source folder.",
  command: "cargo install --locked --path crates/cli",
};

/**
 * The app's own database takes a new port at each start and keeps its password in an owner-only
 * file, so the command reads both from the server folder when it runs. The password never lands
 * in the shell history.
 */
function ownServerCommand(grant: GoogleGrant, folder: string, secretsKeyPath: string): string {
  const password = shellWord(`${folder}/postgres/postgres.password`);
  const pidFile = shellWord(`${folder}/postgres/data/postmaster.pid`);
  const url = `postgresql://postgres:$(cat ${password})@127.0.0.1:$(sed -n 4p ${pidFile})/lifefs`;
  return `DATABASE_URL="${url}" lifefs sources sign-in ${grant} --secrets-key ${shellWord(secretsKeyPath)}`;
}

function stepsFor(grant: GoogleGrant, server: ServerInUse): FixStep[] {
  switch (server.kind) {
    case "own":
      return [
        buildCli,
        {
          text: `With lifefs open, run this in Terminal. Google opens in your browser; sign in to ${grantName(grant)} there.`,
          command: ownServerCommand(grant, server.folder, server.secrets_key_path),
        },
      ];
    case "remote":
    case "environment":
      return [
        buildCli,
        {
          text: `This Mac uses the server at ${server.base_url}. On that server's machine, set DATABASE_URL to its database and run this, with the secrets_key_path from its server config.`,
          command: `lifefs sources sign-in ${grant} --secrets-key "$SECRETS_KEY_PATH"`,
        },
      ];
  }
}

/** The numbered steps that sign Google in again for `grant`. */
export function GoogleSignInSteps({ grant }: { readonly grant: GoogleGrant }) {
  const choice = useServerChoice();
  if (!isTauri()) {
    return (
      <p className="text-caption text-muted">
        Open Settings in the lifefs app to see the sign-in steps.
      </p>
    );
  }
  if (choice.isError) return <SettingError message={failureMessage(choice.error)} />;
  if (choice.data === undefined) return <Skeleton className="h-12 w-full rounded-sm" />;
  return (
    <FixSteps
      label={`Sign in to ${grantName(grant)}`}
      steps={stepsFor(grant, choice.data.in_use)}
    />
  );
}
