import { fakeMicScript, renderSpeechParts } from "./audio";
import { sleep, step, until } from "./log";
import { sendChat, stopThenResume, hasPressTypedText } from "./meet-app-steps";
import type { ChatSend } from "./meet-app-checks";
import { resolve } from "node:path";
import { BrowserDevTools, loadExtension, TabDevTools } from "./devtools";
import { Browser } from "./patchrome";
import { SCRIPT_PARTS } from "./script";

export interface MeetOptions {
  readonly runId: string;
  readonly hostProfile: string;
  readonly botProfile: string;
  readonly workFolder: string;
  // The host speaks the script itself through the fake mic and stays in the call: for when no
  // second account can join, as Meet refuses an unsigned-in guest from an automated browser.
  readonly isSolo?: boolean;
  // Solo on this Mac's dev app: the host also sends a chat line, checks the video shortcut, and
  // stops and resumes from the popup, as `meet-app` does.
  readonly soloAppChecks?: { readonly chatText: string };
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
  readonly isSolo?: boolean;
}

const EXTENSION_DIR = resolve(import.meta.dirname, "../../../apps/extension/dist");
const CALL_CODE = /\b[a-z]{3}-[a-z]{4}-[a-z]{3}\b/;
const CAPTION_FLUSH_MS = 8000;
const SHORTCUT_WAIT_MS = 20_000;

async function dismissTips(browser: Browser): Promise<void> {
  // A late "Got it" tip covers the join button, and the media prompt strips control names.
  await browser.clickIfShown(/^Got it$/).catch(() => false);
  await browser.clickIfShown(/^Continue without microphone and camera$/).catch(() => false);
  await browser.clickIfShown(/^Not now$/).catch(() => false);
}

// `goto` keeps the current tab, and with it an init script added to that tab.
async function openAsHost(host: Browser, navigate: "open" | "goto" = "open"): Promise<string> {
  await host.run("session", "label", "lifefs e2e host");
  await host.run(navigate, "https://meet.new");
  const code = await until("the host gets a meeting code", 45_000, async () => {
    await dismissTips(host);
    if (await host.find(/^Switch here$/))
      throw new Error("the host account is in a call on another device");
    await host.clickIfShown(/^Join now( without camera)?$/);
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
    // A bot with no Google sign-in joins as a guest: Meet keeps "Ask to join" disabled until
    // the guest gives a name.
    const guestName = await bot.find(/^Your name$/, ["textbox"]);
    if (guestName) await bot.run("fill", `@${guestName.ref}`, "lifefs bot");
    return bot.find(/^(Ask to join|Join now( without camera)?)$/);
  });
  await bot.clickIfShown(/^(Ask to join|Join now( without camera)?)$/);
  await admitWhenWaiting(host).catch(() => undefined);
  // The lobby has "Leave call" too, so only the captions button proves the bot is in the call.
  await until("the bot is in the call", 45_000, async () => {
    await dismissTips(bot);
    return bot.find(/^(Turn (on|off) captions|Captions and translation)$/);
  });
}

async function speakPart(speaker: TabDevTools, partIndex: number): Promise<void> {
  const reply = await speaker.evaluateAsGesture(`window.__lifefsSpeak(${String(partIndex)})`);
  const durationMs = typeof reply === "number" ? reply : Number.NaN;
  if (Number.isNaN(durationMs))
    throw new Error(`the fake mic did not report a duration: ${String(reply)}`);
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
  if (options.isSolo) return driveSoloMeet(options, micScript);
  const host = new Browser("host", options.hostProfile, `e2e-host-${options.runId}`);
  const bot = new Browser("bot", options.botProfile, `e2e-bot-${options.runId}`);
  // Held open for the run: the bot's fake mic lasts only as long as this connection.
  let botDevTools: BrowserDevTools | undefined;
  let hostDevTools: BrowserDevTools | undefined;
  let botTab: TabDevTools | undefined;
  try {
    const callCode = await openAsHost(host);
    step(`call ${callCode}, host is in`);
    const url = `https://meet.google.com/${callCode}`;
    await bot.run("session", "label", "lifefs e2e bot");
    const botMarkerUrl = `about:blank#lifefs-e2e-bot-${options.runId}`;
    await bot.run("open", botMarkerUrl);
    botDevTools = await BrowserDevTools.connect(options.botProfile);
    botTab = await TabDevTools.attach(botDevTools, botMarkerUrl);
    await botTab.addInitScript(micScript);
    let chat: ChatSend | undefined;
    let hasTypedText: boolean | undefined;
    for (const partIndex of SCRIPT_PARTS.keys()) {
      await joinCall(bot, host, url);
      if (options.ownApp && partIndex === 0) {
        chat = await sendChat(bot, botTab, options.ownApp.chatText);
        // The host's Meet tab is the active tab, so the app presses the video shortcut now. The
        // press is in the app's log, which the checks read; this wait lets it land first.
        await sleep(SHORTCUT_WAIT_MS);
        hostDevTools = await BrowserDevTools.connect(options.hostProfile);
        const hostMeetTab = await TabDevTools.attachFirst(hostDevTools, "page", url);
        if (!hostMeetTab) throw new Error(`the host has no tab at ${url}`);
        hasTypedText = await hasPressTypedText(hostMeetTab);
        await stopThenResume(hostDevTools, hostMeetTab, options.ownApp.extensionId);
      }
      await speakPart(botTab, partIndex);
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
    botDevTools?.close();
    hostDevTools?.close();
    await Promise.all([host.close(), bot.close()]);
  }
}

// The extension presses Meet's captions control once, and again only after a 45 s answer window,
// as meeting-capture did. Meet ignores a press at times, and a test call is short, so the solo
// host speaks only once the control reads on. The check reads what the extension reads: the
// captions menu button pressed, or the "captions on" icon shown.
const CAPTIONS_ON_WAIT_MS = 120_000;
const IS_CAPTIONS_ON = `(() => [...document.querySelectorAll("i, span")].some((icon) => {
  const text = icon.textContent.trim();
  const button = icon.closest("button, [role=button]");
  return button !== null && (text === "closed_caption" ||
    (text === "translate_cc" && button.getAttribute("aria-pressed") === "true"));
}))()`;

async function waitForCaptionsOn(host: Browser): Promise<void> {
  const startedMs = Date.now();
  await until("Meet's captions control reads on", CAPTIONS_ON_WAIT_MS, async () => {
    const reply = await host.run("eval", IS_CAPTIONS_ON, "--inline");
    return reply.trim() === "true" ? true : undefined;
  });
  step(`captions on after ${String(Math.round((Date.now() - startedMs) / 1000))} s`);
}

async function driveSoloMeet(options: MeetOptions, micScript: string): Promise<MeetCall> {
  const host = new Browser("host", options.hostProfile, `e2e-host-${options.runId}`);
  const markerUrl = `about:blank#lifefs-e2e-${options.runId}`;
  await host.run("open", markerUrl);
  // Without a microphone grant Meet never asks `getUserMedia` and shows "Microphone problem".
  // A grant lasts while the DevTools connection that made it stays open, so it is held here.
  const devtools = await BrowserDevTools.connect(options.hostProfile);
  try {
    const extensionId = await loadExtension(devtools, EXTENSION_DIR);
    step(`extension ${extensionId} loaded in the host Chrome`);
    await devtools.grantMedia("https://meet.google.com");
    // Meet opens the microphone as it loads, so the fake mic must be in place before that.
    const hostTab = await TabDevTools.attach(devtools, markerUrl);
    await hostTab.addInitScript(micScript);
    const callCode = await openAsHost(host, "goto");
    step(`call ${callCode}, host is in alone and speaks the script`);
    await waitForCaptionsOn(host);
    let chat: ChatSend | undefined;
    let hasTypedText: boolean | undefined;
    if (options.soloAppChecks) {
      chat = await sendChat(host, hostTab, options.soloAppChecks.chatText);
      // The Meet tab is active, so the app presses the video shortcut now; the press is in the
      // app's log, which the checks read.
      await sleep(SHORTCUT_WAIT_MS);
      hasTypedText = await hasPressTypedText(hostTab);
      await stopThenResume(devtools, hostTab, extensionId);
      await waitForCaptionsOn(host);
    }
    // Each leave and rejoin of the only person ends the call, and a call that short gets no
    // note; so the solo host stays in for both parts.
    for (const partIndex of SCRIPT_PARTS.keys()) await speakPart(hostTab, partIndex);
    await leaveCall(host);
    step("host left after both parts");
    return {
      callCode,
      callEndedAtUtc: new Date().toISOString(),
      rejoinCount: 0,
      isSolo: true,
      ...(chat ? { chat } : {}),
      ...(hasTypedText === undefined ? {} : { hasPressTypedText: hasTypedText }),
    };
  } finally {
    devtools.close();
    await host.close();
  }
}
