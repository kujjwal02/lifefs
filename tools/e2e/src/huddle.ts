import { fakeMicScript, renderSpeechParts } from "./audio";
import { sleep, step, until } from "./log";
import { Browser } from "./patchrome";
import { SCRIPT_PARTS } from "./script";

export interface HuddleOptions {
  readonly runId: string;
  readonly ownerProfile: string;
  readonly botProfile: string;
  readonly conversationUrl: string;
  readonly botConversationUrl: string;
  readonly workFolder: string;
}

export interface SpikeFinding {
  readonly canStart: boolean;
  readonly canJoin: boolean;
  readonly canSpeakThroughFakeMic: boolean;
  readonly huddleControlNames: readonly string[];
  readonly note: string;
}

const START_HUDDLE = /^(Start a huddle|Huddle|Start huddle)/i;
const JOIN_HUDDLE = /^Join( the)? huddle/i;
const LEAVE_HUDDLE = /^(Leave|Leave huddle)$/i;
const SPEAK_DURATION_FALLBACK_MS = 20_000;

async function openConversation(
  browser: Browser,
  url: string,
  micScript: string | undefined,
): Promise<void> {
  await browser.run("open", "about:blank");
  if (micScript !== undefined) {
    await browser.run(
      "cdp",
      "Page.addScriptToEvaluateOnNewDocument",
      JSON.stringify({ source: micScript }),
    );
  }
  await browser.run("goto", url, "--wait", "networkidle");
}

async function huddleControls(browser: Browser): Promise<string[]> {
  const nodes = await browser.nodes();
  return nodes
    .filter((node) => /huddle/i.test(node.name))
    .map((node) => `${node.role}: ${node.name}`);
}

// The 0.5-slot spike: can automation start a huddle in Slack web, and can a second account join it?
export async function runSpike(options: HuddleOptions): Promise<SpikeFinding> {
  const wavPaths = await renderSpeechParts(options.workFolder);
  const micScript = await fakeMicScript(wavPaths);
  const bot = new Browser("bot", options.botProfile, `e2e-spike-bot-${options.runId}`);
  const owner = new Browser("owner", options.ownerProfile, `e2e-spike-owner-${options.runId}`);
  try {
    await openConversation(bot, options.botConversationUrl, micScript);
    const controlNames = await huddleControls(bot);
    const canStart = await bot.clickIfShown(START_HUDDLE);
    step(`bot start huddle clicked: ${String(canStart)}`);
    const isInHuddle =
      canStart &&
      (await until("the bot is in a huddle", 30_000, () => bot.find(LEAVE_HUDDLE)).catch(
        () => undefined,
      )) !== undefined;
    await openConversation(owner, options.conversationUrl, undefined);
    const canJoin =
      isInHuddle &&
      (await until("the owner sees Join huddle", 30_000, async () =>
        owner.clickIfShown(JOIN_HUDDLE),
      ).catch(() => false));
    const speech = isInHuddle
      ? await bot.run("eval", "window.__lifefsSpeak(0)", "--main-world", "--inline").catch(() => "")
      : "";
    return {
      canStart: isInHuddle,
      canJoin,
      canSpeakThroughFakeMic: Number.parseInt(speech.trim(), 10) > 0,
      huddleControlNames: controlNames,
      note: "Slack may refuse the fake microphone or ask for a permission dialog. Read the control names above.",
    };
  } finally {
    await Promise.all([bot.close(), owner.close()]);
  }
}

// The huddle run: the bot starts the huddle and speaks, leaves and rejoins once, then ends it.
export async function driveHuddle(
  options: HuddleOptions,
): Promise<{ callCode: string; callEndedAtUtc: string; rejoinCount: number }> {
  const wavPaths = await renderSpeechParts(options.workFolder);
  const micScript = await fakeMicScript(wavPaths);
  const bot = new Browser("bot", options.botProfile, `e2e-huddle-bot-${options.runId}`);
  const owner = new Browser("owner", options.ownerProfile, `e2e-huddle-owner-${options.runId}`);
  try {
    await openConversation(owner, options.conversationUrl, undefined);
    await openConversation(bot, options.botConversationUrl, micScript);
    for (const partIndex of SCRIPT_PARTS.keys()) {
      const isFirst = partIndex === 0;
      await until(
        "the bot enters the huddle",
        45_000,
        async () =>
          (await bot.clickIfShown(isFirst ? START_HUDDLE : JOIN_HUDDLE)) ||
          (await bot.find(LEAVE_HUDDLE)),
      );
      if (isFirst)
        await until("the owner joins the huddle", 45_000, () => owner.clickIfShown(JOIN_HUDDLE));
      await bot.run(
        "eval",
        `window.__lifefsSpeak(${String(partIndex)})`,
        "--main-world",
        "--inline",
      );
      await sleep(SPEAK_DURATION_FALLBACK_MS);
      await bot.clickIfShown(LEAVE_HUDDLE);
      step(`bot left the huddle after part ${String(partIndex)}`);
    }
    await owner.clickIfShown(LEAVE_HUDDLE);
    return {
      callCode: options.runId,
      callEndedAtUtc: new Date().toISOString(),
      rejoinCount: SCRIPT_PARTS.length - 1,
    };
  } finally {
    await Promise.all([bot.close(), owner.close()]);
  }
}
