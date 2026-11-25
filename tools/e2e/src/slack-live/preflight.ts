// Checks the Mac before the pass touches anything. Every failed check names its cause and its fix,
// and the pass starts only when all of them hold.

import { isAppRunning, isInHuddle, isTerminalTrusted } from "./ax";
import { BLACKHOLE, DEV, MIN_FREE_DISK_GB, SLACK_BUNDLE_ID, SWITCH_AUDIO_SOURCE } from "./config";
import { freeDiskGb, hasAudioDevice } from "./mac";
import { stackStatus } from "./stack";
import { run } from "./shell";
import { PRIVACY_RECORDS_MS } from "./timers";

interface Check {
  readonly name: string;
  /** Undefined when the check holds, else the cause and the fix. */
  readonly problem: () => Promise<string | undefined>;
}

/** The order of the privacy codes `lifefs-desktop --privacy-records` prints. */
const PRIVACY_RECORDS = ["System Audio Recording", "Screen Recording", "Accessibility"] as const;
const ALLOWED = "0";
const INSTALLED_LIFEFS_BUNDLE_ID = "app.lifefs.desktop";

async function privacyProblem(desktopBinary: string): Promise<string | undefined> {
  const ran = await run([desktopBinary, "--privacy-records"], { timeoutMs: PRIVACY_RECORDS_MS });
  if (ran.exitCode !== 0)
    return `${desktopBinary} --privacy-records exited ${String(ran.exitCode)}`;
  const codes = ran.stdout.trim().split(" ");
  const refused = PRIVACY_RECORDS.filter((_, index) => codes[index] !== ALLOWED);
  if (refused.length === 0) return undefined;
  return (
    `the terminal lacks ${refused.join(", ")} (codes "${ran.stdout.trim()}"): ` +
    "grant them to this terminal app in System Settings > Privacy & Security, then restart it"
  );
}

async function diskProblem(repoRoot: string): Promise<string | undefined> {
  const freeGb = await freeDiskGb(repoRoot);
  return freeGb >= MIN_FREE_DISK_GB
    ? undefined
    : `${freeGb.toFixed(1)} GB free, the pass needs ${String(MIN_FREE_DISK_GB)} GB: clear target dirs or caches`;
}

const STACK_PROCESSES = ["postgres", "server", "desktop"] as const;

async function stackProblem(): Promise<string | undefined> {
  let status: Map<string, string>;
  try {
    status = await stackStatus();
  } catch {
    return "process-compose does not answer on its socket: start the stack with `just dev`";
  }
  const down = STACK_PROCESSES.filter((name) => status.get(name) !== "Running");
  return down.length === 0
    ? undefined
    : `${down.join(", ")} not running under process-compose: run \`just dev\` and wait for it`;
}

export function preflightChecks(repoRoot: string, desktopBinary: string): readonly Check[] {
  return [
    { name: "disk", problem: () => diskProblem(repoRoot) },
    {
      name: "Accessibility for the terminal",
      problem: async () =>
        (await isTerminalTrusted())
          ? undefined
          : "the terminal is not trusted for Accessibility: add it in System Settings > Privacy & Security > Accessibility",
    },
    { name: "privacy grants", problem: () => privacyProblem(desktopBinary) },
    {
      name: "SwitchAudioSource",
      problem: () =>
        Promise.resolve(
          Bun.which(SWITCH_AUDIO_SOURCE) === null
            ? `no ${SWITCH_AUDIO_SOURCE} on PATH: install it with \`brew install switchaudio-osx\``
            : undefined,
        ),
    },
    {
      name: "BlackHole",
      problem: async () =>
        (await hasAudioDevice(BLACKHOLE, "input")) && (await hasAudioDevice(BLACKHOLE, "output"))
          ? undefined
          : `no "${BLACKHOLE}" input and output: install it with \`brew install blackhole-2ch\` and reboot`,
    },
    {
      name: "Slack running",
      problem: async () =>
        (await isAppRunning(SLACK_BUNDLE_ID))
          ? undefined
          : "Slack is not running: open Slack and sign in",
    },
    {
      name: "installed lifefs quit",
      // It would record the test huddles to the live server.
      problem: async () =>
        (await isAppRunning(INSTALLED_LIFEFS_BUNDLE_ID))
          ? "the installed lifefs app is running: quit it from its tray menu"
          : undefined,
    },
    {
      name: "not in a huddle",
      // The pass leaves its huddle at the end, which would end one the owner is in.
      problem: async () =>
        (await isInHuddle()) ? "Slack is in a huddle: leave it before the pass" : undefined,
    },
    { name: "dev stack up", problem: stackProblem },
    {
      name: "dev token",
      problem: async () =>
        (await Bun.file(DEV.deviceToken).exists())
          ? undefined
          : `no ${DEV.deviceToken}: \`just dev\` writes it once the server is up`,
    },
  ];
}

/** Runs every check and gives one line per check; the pass may start when none failed. */
export async function preflight(
  checks: readonly Check[],
): Promise<{ isPassing: boolean; lines: string[] }> {
  const lines: string[] = [];
  let isPassing = true;
  for (const check of checks) {
    const problem = await check
      .problem()
      .catch((error: unknown) => (error instanceof Error ? error.message : String(error)));
    if (problem !== undefined) isPassing = false;
    lines.push(problem === undefined ? `ok: ${check.name}` : `FAIL: ${check.name}: ${problem}`);
  }
  return { isPassing, lines };
}
