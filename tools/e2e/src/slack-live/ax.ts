// The `lifefs-ax` tool: Slack's huddle controls and the lifefs tray, pressed through the
// accessibility API. Each call reads the app once and answers in one JSON line.

import { z } from "zod";
import { SLACK_BUNDLE_ID } from "./config";
import { run } from "./shell";
import {
  AX_EXIT_MARGIN_MS,
  AX_ONE_READ_MS,
  LEAVE_PRESS_MS,
  MENU_CANCEL_MS,
  MIC_MENU_MS,
  TRAY_OPEN_MS,
} from "./timers";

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

async function ax(args: readonly string[], childTimeoutMs: number): Promise<AxOutcome> {
  const ran = await run([axBinary(), ...args], { timeoutMs: childTimeoutMs });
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
    isFound: ran.exitCode === FOUND,
    elapsedMs: answer.elapsed_ms ?? 0,
    nodesRead: answer.nodes_read ?? 0,
  };
}

const axOnce = (args: readonly string[]): Promise<AxOutcome> => ax(args, AX_ONE_READ_MS);

/** Passes the deadline to the tool; the child is killed if the tool overruns it. */
const axWithin = (args: readonly string[], timeoutMs: number): Promise<AxOutcome> =>
  ax([...args, "--timeout-ms", String(timeoutMs)], timeoutMs + AX_EXIT_MARGIN_MS);

export const isTerminalTrusted = async (): Promise<boolean> => (await axOnce(["trust"])).isFound;
export const isAppRunning = async (bundleId: string): Promise<boolean> =>
  (await axOnce(["app", "--app", `bundle:${bundleId}`])).isFound;

const SLACK_APP = ["--app", `bundle:${SLACK_BUNDLE_ID}`] as const;
const slack = [...SLACK_APP, "--root", "main-window"] as const;
/** The channel header shows it while in the huddle; that header may sit in any Slack window. */
const LEAVE_HUDDLE = ["--description", "Leave huddle"] as const;
const slackAnyWindow = [...SLACK_APP, "--root", "any-window"] as const;

/** Presses Slack's header button for the channel's huddle, then the preview's Start, if shown. */
export async function startHuddle(channelName: string, timeoutMs: number): Promise<AxOutcome> {
  const pressed = await axWithin(
    ["press", ...slack, "--description-prefix", `Start huddle in ${channelName}`],
    timeoutMs,
  );
  if (!pressed.isFound) throw new Error(`no "Start huddle in ${channelName}" button in Slack`);
  return pressed;
}

/** Slack 4.52 may show a preview first; its Start button sits in any window. */
export const pressPreviewStart = (timeoutMs: number): Promise<AxOutcome> =>
  axWithin(
    ["press", ...slackAnyWindow, "--role", "AXButton", "--description", "Start Huddle"],
    timeoutMs,
  );

export const waitInHuddle = (timeoutMs: number): Promise<AxOutcome> =>
  axWithin(["wait", ...slackAnyWindow, ...LEAVE_HUDDLE], timeoutMs);

export const isInHuddle = async (): Promise<boolean> =>
  (await axOnce(["state", ...slackAnyWindow, ...LEAVE_HUDDLE])).isFound;

export const waitHuddleButton = (channelName: string, timeoutMs: number): Promise<AxOutcome> =>
  axWithin(["wait", ...slack, "--description-prefix", `Start huddle in ${channelName}`], timeoutMs);

export async function leaveHuddle(timeoutMs: number): Promise<AxOutcome> {
  const pressed = await axWithin(["press", ...slackAnyWindow, ...LEAVE_HUDDLE], LEAVE_PRESS_MS);
  if (!pressed.isFound) throw new Error('no "Leave huddle" button in Slack');
  const left = await axWithin(["wait", ...slackAnyWindow, ...LEAVE_HUDDLE, "--gone"], timeoutMs);
  if (!left.isFound) {
    throw new Error(
      `Slack still shows "Leave huddle" ${String(timeoutMs)} ms after the press: it is still in the huddle`,
    );
  }
  return pressed;
}

/** The dev app runs as a bare binary under `cargo tauri dev`, so macOS lists it with no bundle
 * id; the tray is found by the binary's path instead. */
function tray(): readonly string[] {
  const targetDir = process.env["LIFEFS_TARGET_DIR"];
  if (!targetDir)
    throw new Error("LIFEFS_TARGET_DIR is unset: run the pass through `just live-slack`");
  return ["--app", `executable:${targetDir}/debug/lifefs-desktop`, "--root", "menu-extras"];
}

/** Opens the lifefs dev tray menu and presses its Stop item. */
export async function pressTrayStop(timeoutMs: number): Promise<AxOutcome> {
  const trayScope = tray();
  const opened = await axWithin(["press", ...trayScope, "--role", "AXMenuBarItem"], TRAY_OPEN_MS);
  if (!opened.isFound) throw new Error("no lifefs dev tray item in the menu bar");
  const stopped = await axWithin(
    ["press", ...trayScope, "--role", "AXMenuItem", "--title-prefix", "Stop recording"],
    timeoutMs,
  );
  if (!stopped.isFound) {
    await axWithin(
      ["press", ...trayScope, "--role", "AXMenu", "--action", "cancel"],
      MENU_CANCEL_MS,
    );
    throw new Error('the lifefs tray menu has no "Stop recording" item');
  }
  return stopped;
}

const AUDIO_SETTINGS = ["--description", "Audio settings"] as const;

/**
 * Picks `device` as Slack's huddle microphone in the "Audio settings" menu. The menu lists
 * microphones before speakers, so the first item titled with the device's name is its microphone.
 * Slack fills the menu a moment after joining: false while the item is not there yet.
 */
export async function pickSlackMic(device: string): Promise<boolean> {
  const opened = await axWithin(["press", ...slackAnyWindow, ...AUDIO_SETTINGS], MIC_MENU_MS);
  if (!opened.isFound) return false;
  // The open menu is the focused window; a walk of `any-window` reads none of it.
  const picked = await axWithin(
    [
      "press",
      ...SLACK_APP,
      "--root",
      "focused-window",
      "--role",
      "AXMenuItem",
      "--title-prefix",
      device,
    ],
    MIC_MENU_MS,
  );
  if (!picked.isFound)
    await axWithin(["press", ...slackAnyWindow, ...AUDIO_SETTINGS], MENU_CANCEL_MS);
  return picked.isFound;
}
