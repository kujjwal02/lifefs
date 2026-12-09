import { fakeMicScript, renderSpeechParts } from "./audio";
import { sleep, step, until } from "./log";
import { sendChat, stopThenResume, hasPressTypedText } from "./meet-app-steps";
import type { ChatSend } from "./meet-app-checks";
import { Browser } from "./patchrome";
import { SCRIPT_PARTS } from "./script";

export interface MeetOptions {
  readonly runId: string;
  readonly hostProfile: string;
  readonly botProfile: string;
  readonly workFolder: string;
  // Set for a run on the run's own dev app: the id of the loaded lifefs extension, and the text
  // the bot sends as chat.
  readonly ownApp?: { readonly extensionId: string; readonly chatText: string };
}

export interface MeetCall {
  readonly callCode: string;
  readonly callEndedAtUtc: string;
  readonly rejoinCount: number;
  readonly chat?: ChatSend;
  readonly hasPressTypedText?: boolean;
}

const CALL_CODE = /\b[a-z]{3}-[a-z]{4}-[a-z]{3}\b/;
const CAPTION_FLUSH_MS = 8000;
const SHORTCUT_WAIT_MS = 20_000;

async function dismissTips(browser: Browser): Promise<void> {
  // A late "Got it" tip covers the join button, and the media prompt strips control names.
  await browser.clickIfShown(/^Got it$/).catch(() => false);
  await browser.clickIfShown(/^Continue without microphone and camera$/).catch(() => false);
  await browser.clickIfShown(/^Not now$/).catch(() => false);
}

async function openAsHost(host: Browser): Promise<string> {
  await host.run("session", "label", "lifefs e2e host");
  await host.run("open", "https://meet.new");
  const code = await until("the host gets a meeting code", 45_000, async () => {
    await dismissTips(host);
    if (await host.find(/^Switch here$/))
      throw new Error("the host account is in a call on another device");
    await host.clickIfShown(/^Join now$/);
    const text = await host.run("text", "--inline");
    return CALL_CODE.exec(text)?.[0];
  });
  await until("the host is in the call", 45_000, async () => {
    await dismissTips(host);
    return host.find(/^Leave call$/);
  });
  return code;
}

async function admitWhenWaiting(host: Browser): Promise<void> {
  let isPeopleOpen = false;
  const admit = await until("the host sees a guest waiting", 60_000, async () => {
    await dismissTips(host);
    const button = await host.find(/^Admit(?! (one guest|\d+ guests)$)\b/);
    if (button) return button;
    await host.clickIfShown(/^Admit (one guest|\d+ guests)$/);
    if (!isPeopleOpen) isPeopleOpen = await host.clickIfShown(/^People$/);
    return undefined;
  });
  await host.run("click", `@${admit.ref}`);
}

async function joinCall(bot: Browser, host: Browser, url: string): Promise<void> {
  await bot.run("goto", url);
  await until("the bot sees the join screen", 60_000, async () => {
    await dismissTips(bot);
    return bot.find(/^(Ask to join|Join now)$/);
  });
  await bot.clickIfShown(/^(Ask to join|Join now)$/);
  await admitWhenWaiting(host).catch(() => undefined);
  // The lobby has "Leave call" too, so only the captions button proves the bot is in the call.
  await until("the bot is in the call", 45_000, async () => {
    await dismissTips(bot);
    return bot.find(/^(Turn (on|off) captions|Captions and translation)$/);
  });
}

async function speakPart(bot: Browser, partIndex: number): Promise<void> {
  const reply = await bot.run(
    "eval",
    `window.__lifefsSpeak(${String(partIndex)})`,
    "--main-world",
    "--inline",
  );
  const durationMs = Number.parseInt(reply.trim(), 10);
  if (Number.isNaN(durationMs))
    throw new Error(`the fake mic did not report a duration: ${reply.trim()}`);
  step(`bot speaks part ${String(partIndex)} for ${String(durationMs)} ms`);
  await sleep(durationMs + CAPTION_FLUSH_MS);
}

async function leaveCall(browser: Browser): Promise<void> {
  const leave = await until("a Leave call button", 20_000, () => browser.find(/^Leave call$/));
  await browser.run("click", `@${leave.ref}`);
}

// Runs the call and returns when the host has left. Throws on the first step that fails.
export async function driveMeet(options: MeetOptions): Promise<MeetCall> {
  const wavPaths = await renderSpeechParts(options.workFolder);
  const micScript = await fakeMicScript(wavPaths);
  const host = new Browser("host", options.hostProfile, `e2e-host-${options.runId}`);
  const bot = new Browser("bot", options.botProfile, `e2e-bot-${options.runId}`);
  try {
    const callCode = await openAsHost(host);
    step(`call ${callCode}, host is in`);
    const url = `https://meet.google.com/${callCode}`;
    await bot.run("session", "label", "lifefs e2e bot");
    await bot.run("open", "about:blank");
    await bot.run(
      "cdp",
      "Page.addScriptToEvaluateOnNewDocument",
      JSON.stringify({ source: micScript }),
    );
    let chat: ChatSend | undefined;
    let hasTypedText: boolean | undefined;
    for (const partIndex of SCRIPT_PARTS.keys()) {
      await joinCall(bot, host, url);
      if (options.ownApp && partIndex === 0) {
        chat = await sendChat(bot, options.ownApp.chatText);
        // The host's Meet tab is the active tab, so the app presses the video shortcut now. The
        // press is in the app's log, which the checks read; this wait lets it land first.
        await sleep(SHORTCUT_WAIT_MS);
        hasTypedText = await hasPressTypedText(host);
        await stopThenResume(host, options.ownApp.extensionId);
      }
      await speakPart(bot, partIndex);
      await leaveCall(bot);
      step(`bot left after part ${String(partIndex)}`);
    }
    await leaveCall(host);
    return {
      callCode,
      callEndedAtUtc: new Date().toISOString(),
      rejoinCount: SCRIPT_PARTS.length - 1,
      ...(chat ? { chat } : {}),
      ...(hasTypedText === undefined ? {} : { hasPressTypedText: hasTypedText }),
    };
  } finally {
    await Promise.all([host.close(), bot.close()]);
  }
}
