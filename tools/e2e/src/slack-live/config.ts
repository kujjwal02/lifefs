// The ids a live pass needs, from the gitignored `config/live-slack.local.json`, and the fixed
// paths of the dev stack. The file is read once; an error names the field that is wrong.

import { homedir } from "node:os";
import { join } from "node:path";
import { z } from "zod";

const LOCAL_CONFIG_PATH = "config/live-slack.local.json";

const localConfig = z.strictObject({
  slackTeamId: z.string().regex(/^T[A-Z0-9]+$/, "a Slack team id such as T0123ABCD"),
  slackChannelId: z.string().regex(/^C[A-Z0-9]+$/, "a Slack channel id such as C0123ABCD"),
  slackChannelName: z.string().min(1),
});
export type LocalConfig = z.infer<typeof localConfig>;

export async function loadLocalConfig(repoRoot: string): Promise<LocalConfig> {
  const path = join(repoRoot, LOCAL_CONFIG_PATH);
  const file = Bun.file(path);
  if (!(await file.exists())) {
    throw new Error(
      `no ${LOCAL_CONFIG_PATH}: copy config/live-slack.example.json there and fill in the ids`,
    );
  }
  const parsed = localConfig.safeParse(await file.json());
  if (!parsed.success) {
    const issue = parsed.error.issues[0];
    const field = issue?.path.join(".") ?? "(file)";
    throw new Error(`${LOCAL_CONFIG_PATH} field "${field}": ${issue?.message ?? "invalid"}`);
  }
  return parsed.data;
}

const devDir = process.env["LIFEFS_DEV_DIR"] ?? join(homedir(), ".config/lifefs-devbuild");
const appDataDir = join(homedir(), "Library/Application Support/app.lifefs.dev.desktop");

/** Where the dev stack keeps its state (scripts/dev-stack.sh, config/app-ids.toml). */
export const DEV = {
  dir: devDir,
  deviceToken: join(devDir, "device.token"),
  processComposeSocket: join(devDir, "process-compose.sock"),
  databaseUrl: "postgres://lifefs@127.0.0.1:54329/lifefs",
  appDataDir,
  outbox: join(appDataDir, "outbox.sqlite"),
  callMedia: join(appDataDir, "calls"),
} as const;

export const SLACK_BUNDLE_ID = "com.tinyspeck.slackmacgap";
export const MC_APP_NAME = "Meeting Capture";
export const MC_PROCESS = "meeting-capture";
export const BLACKHOLE = "BlackHole 2ch";
/** Found on PATH: Homebrew installs it in /opt/homebrew/bin on Apple silicon, /usr/local/bin on Intel. */
export const SWITCH_AUDIO_SOURCE = "SwitchAudioSource";
/** A debug build, the call media and the model files need room. */
export const MIN_FREE_DISK_GB = 10;
