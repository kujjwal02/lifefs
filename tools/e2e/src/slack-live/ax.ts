// The `lifefs-ax` tool: Slack's huddle controls and the lifefs tray, pressed through the
// accessibility API. Each call reads the app once and answers in one JSON line.

import { z } from "zod";
import { SLACK_BUNDLE_ID } from "./config";
import { pidsOf, run } from "./shell";

const axAnswer = z.looseObject({
  elapsed_ms: z.number().optional(),
  nodes_read: z.number().optional(),
  error: z.string().optional(),
});

export interface AxOutcome {
  readonly isFound: boolean;
  readonly elapsedMs: number;
  readonly nodesRead: number;
}

const axBinary = (): string => {
  const binary = process.env["LIFEFS_AX_BIN"];
  if (!binary) throw new Error("LIFEFS_AX_BIN is unset: run the pass through `just live-slack`");
  return binary;
};

/** lifefs-ax exits 0 when it found the control, 1 when not, 2 on a usage or system error. */
const FOUND = 0;
const NOT_FOUND = 1;

async function ax(args: readonly string[]): Promise<AxOutcome> {
  const ran = await run([axBinary(), ...args]);
  if (ran.exitCode !== FOUND && ran.exitCode !== NOT_FOUND) {
    throw new Error(
      `lifefs-ax ${args.join(" ")} exited ${String(ran.exitCode)}: ${ran.stdout.trim()} ${ran.stderr.trim()}`.slice(
        0,
        400,
      ),
    );
  }
  const answer = axAnswer.parse(JSON.parse(ran.stdout));
  return {
    isFound: ran.exitCode === 0,
    elapsedMs: answer.elapsed_ms ?? 0,
    nodesRead: answer.nodes_read ?? 0,
  };
}

export const isTerminalTrusted = async (): Promise<boolean> => (await ax(["trust"])).isFound;
export const isAppRunning = async (bundleId: string): Promise<boolean> =>
  (await ax(["app", "--bundle-id", bundleId])).isFound;

const slack = ["--bundle-id", SLACK_BUNDLE_ID, "--root", "main-window"] as const;
/** The channel header shows it while in the huddle; that header may sit in any Slack window. */
const LEAVE_HUDDLE = ["--description", "Leave huddle"] as const;
const slackAnyWindow = ["--bundle-id", SLACK_BUNDLE_ID, "--root", "any-window"] as const;

/** Presses Slack's header button for the channel's huddle, then the preview's Start, if shown. */
export async function startHuddle(channelName: string, timeoutMs: number): Promise<AxOutcome> {
  const pressed = await ax([
    "press",
    ...slack,
    "--description-prefix",
    `Start huddle in ${channelName}`,
    "--timeout-ms",
    String(timeoutMs),
  ]);
  if (!pressed.isFound) throw new Error(`no "Start huddle in ${channelName}" button in Slack`);
  return pressed;
}

/** Slack 4.52 may show a preview first; its Start button sits in any window. */
export const pressPreviewStart = (timeoutMs: number): Promise<AxOutcome> =>
  ax([
    "press",
    "--bundle-id",
    SLACK_BUNDLE_ID,
    "--root",
    "any-window",
    "--role",
    "AXButton",
    "--description",
    "Start Huddle",
    "--timeout-ms",
    String(timeoutMs),
  ]);

export const waitInHuddle = (timeoutMs: number): Promise<AxOutcome> =>
  ax(["wait", ...slackAnyWindow, ...LEAVE_HUDDLE, "--timeout-ms", String(timeoutMs)]);

export const isInHuddle = async (): Promise<boolean> =>
  (await ax(["state", ...slackAnyWindow, ...LEAVE_HUDDLE])).isFound;

export const waitHuddleButton = (channelName: string, timeoutMs: number): Promise<AxOutcome> =>
  ax([
    "wait",
    ...slack,
    "--description-prefix",
    `Start huddle in ${channelName}`,
    "--timeout-ms",
    String(timeoutMs),
  ]);

export async function leaveHuddle(timeoutMs: number): Promise<AxOutcome> {
  const pressed = await ax(["press", ...slackAnyWindow, ...LEAVE_HUDDLE, "--timeout-ms", "2000"]);
  if (!pressed.isFound) throw new Error('no "Leave huddle" button in Slack');
  await ax([
    "wait",
    ...slackAnyWindow,
    ...LEAVE_HUDDLE,
    "--gone",
    "--timeout-ms",
    String(timeoutMs),
  ]);
  return pressed;
}

/** The dev app runs as a bare binary under `cargo tauri dev`, so macOS lists it with no bundle
 * id; the tray is found by the binary's pid instead. */
async function tray(): Promise<readonly string[]> {
  const targetDir = process.env["LIFEFS_TARGET_DIR"];
  if (!targetDir)
    throw new Error("LIFEFS_TARGET_DIR is unset: run the pass through `just live-slack`");
  const [pid] = await pidsOf(`${targetDir}/debug/lifefs-desktop$`);
  if (pid === undefined) throw new Error("the dev desktop app is not running");
  return ["--pid", String(pid), "--root", "menu-extras"];
}

/** Opens the lifefs dev tray menu and presses its Stop item. */
export async function pressTrayStop(timeoutMs: number): Promise<AxOutcome> {
  const trayScope = await tray();
  const opened = await ax([
    "press",
    ...trayScope,
    "--role",
    "AXMenuBarItem",
    // The app opens its menu on a mouse-up and ignores AXPress.
    "--action",
    "click",
    "--timeout-ms",
    "2000",
  ]);
  if (!opened.isFound) throw new Error("no lifefs dev tray item in the menu bar");
  const stopped = await ax([
    "press",
    ...trayScope,
    "--role",
    "AXMenuItem",
    "--title-prefix",
    "Stop recording",
    "--timeout-ms",
    String(timeoutMs),
  ]);
  if (!stopped.isFound) {
    await ax([
      "press",
      ...trayScope,
      "--role",
      "AXMenu",
      "--action",
      "cancel",
      "--timeout-ms",
      "500",
    ]);
    throw new Error('the lifefs tray menu has no "Stop recording" item');
  }
  return stopped;
}
