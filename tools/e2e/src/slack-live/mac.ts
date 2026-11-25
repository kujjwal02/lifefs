// What the pass borrows from the Mac: the system mic input, Meeting Capture, Slack's window and
// the speaker. Each change pushes its undo before it is made.

import {
  MC_APP_NAME,
  MC_PROCESS,
  BLACKHOLE,
  SWITCH_AUDIO_SOURCE,
  type LocalConfig,
} from "./config";
import type { Restorer } from "./restore";
import { output, pidsOf, run } from "./shell";
import { MAC_TOOL_MS, MC_QUIT_MS, MC_START_MS, SPEECH_MS } from "./timers";
import { waitFor } from "./wait";

const mcPids = (): Promise<number[]> => pidsOf(`/${MC_PROCESS}$`);

const isMcRunning = async (): Promise<boolean> => (await mcPids()).length > 0;

/** Quits mc, so it does not record the test huddle, and starts it again at the end. */
export async function quitMc(restorer: Restorer): Promise<boolean> {
  if (!(await isMcRunning())) return false;
  restorer.push(`${MC_APP_NAME} running again`, async () => {
    await output(["open", "-g", "-a", MC_APP_NAME], { timeoutMs: MAC_TOOL_MS });
    await waitFor(`${MC_APP_NAME} to start`, MC_START_MS, async () =>
      (await isMcRunning()) ? true : undefined,
    );
  });
  await output(["osascript", "-e", `quit app "${MC_APP_NAME}"`], { timeoutMs: MC_QUIT_MS });
  await waitFor(`${MC_APP_NAME} to quit`, MC_QUIT_MS, async () =>
    (await isMcRunning()) ? undefined : true,
  );
  return true;
}

async function currentInput(): Promise<string> {
  return (
    await output([SWITCH_AUDIO_SOURCE, "-c", "-t", "input"], { timeoutMs: MAC_TOOL_MS })
  ).trim();
}

async function setInput(device: string): Promise<void> {
  await output([SWITCH_AUDIO_SOURCE, "-t", "input", "-s", device], { timeoutMs: MAC_TOOL_MS });
  const now = await currentInput();
  if (now !== device) throw new Error(`the system input is "${now}", not "${device}"`);
}

/**
 * Routes `say` into the huddle: the system input becomes BlackHole, and Slack, set to follow the
 * system default, hears it. The owner's own input comes back at the end.
 */
export async function routeSpeechToMic(restorer: Restorer): Promise<string> {
  const ownInput = await currentInput();
  restorer.push(`system input back to "${ownInput}"`, () => setInput(ownInput));
  await setInput(BLACKHOLE);
  return ownInput;
}

/** Speaks into BlackHole. The call returns when `say` has finished. */
export async function speak(sentence: string): Promise<void> {
  await output(["say", "-a", BLACKHOLE, sentence], { timeoutMs: SPEECH_MS });
}

/** Opens the channel in Slack without taking focus from the terminal. */
export async function openChannel(config: LocalConfig): Promise<void> {
  const link = `slack://channel?team=${config.slackTeamId}&id=${config.slackChannelId}`;
  await output(["open", "-g", link], { timeoutMs: MAC_TOOL_MS });
}

export async function freeDiskGb(path: string): Promise<number> {
  const lines = (await output(["df", "-k", path], { timeoutMs: MAC_TOOL_MS })).trim().split("\n");
  const availableKb = Number(lines.at(-1)?.split(/\s+/)[3]);
  return availableKb / 1024 / 1024;
}

export async function hasAudioDevice(name: string, kind: "input" | "output"): Promise<boolean> {
  const ran = await run([SWITCH_AUDIO_SOURCE, "-a", "-t", kind], { timeoutMs: MAC_TOOL_MS });
  return ran.stdout.split("\n").some((line) => line.trim() === name);
}
