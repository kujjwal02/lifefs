import { sleep, step, until } from "./log";
import type { Browser } from "./patchrome";
import type { ChatSend } from "./meet-app-checks";

// Browser steps that only the own-app run needs. They run on the host, which has the lifefs
// extension, and on the bot, which sends the chat line.

const POPUP_PORT_NAME = "lifefs-meet-popup";
const RESUME_GAP_MS = 10_000;

const evalMain = (browser: Browser, expression: string): Promise<string> =>
  browser.run("eval", expression, "--main-world", "--inline");

export async function sendChat(bot: Browser, text: string): Promise<ChatSend> {
  await until("the bot opens the chat panel", 30_000, async () => {
    if (await bot.find(/^Chat with everyone$/)) return bot.clickIfShown(/^Chat with everyone$/);
    return (await bot.find(/^Close$/, ["button"])) ?? undefined;
  });
  const box = await until("the bot sees the chat box", 30_000, async () =>
    bot.find(/message/i, ["textbox"]),
  );
  // Each patchrome call can take seconds, so the send is bounded by the times around the fill and
  // the Enter press.
  const fillStartedAtUtc = new Date().toISOString();
  await bot.run("fill", `@${box.ref}`, text);
  await bot.run("press", "Enter");
  const sentAtUtc = new Date().toISOString();
  step(
    `chat fill and Enter took ${String(Date.parse(sentAtUtc) - Date.parse(fillStartedAtUtc))} ms`,
  );
  return { fillStartedAtUtc, sentAtUtc, text };
}

// Runs `body` on an extension page, where `meetTabId` names the call's tab and `port` is the
// popup port. The popup page is the only sender the worker accepts for stop and resume.
async function onPopupPage(host: Browser, extensionId: string, body: string): Promise<string> {
  await host.run("open", `chrome-extension://${extensionId}/popup/popup.html`);
  const reply = await evalMain(
    host,
    `(async () => {
      const [meetTab] = await chrome.tabs.query({ url: "https://meet.google.com/*" });
      const port = chrome.runtime.connect({ name: ${JSON.stringify(POPUP_PORT_NAME)} });
      ${body}
      port.disconnect();
      await chrome.tabs.update(meetTab.id, { active: true });
      return "ok";
    })()`,
  );
  return reply.trim();
}

// Stop, wait, resume, as a user does in the popup. Opening the popup also grants the tab's video
// stream, which the shortcut check below does not need.
export async function stopThenResume(host: Browser, extensionId: string): Promise<void> {
  const send = (type: string): string =>
    `port.postMessage({ type: ${JSON.stringify(type)}, tab_id: meetTab.id });`;
  await onPopupPage(
    host,
    extensionId,
    `${send("stop_recording")} await new Promise((r) => setTimeout(r, ${String(RESUME_GAP_MS)}));`,
  );
  step("popup Stop sent");
  await sleep(1000);
  await onPopupPage(host, extensionId, send("resume_recording"));
  step("popup Resume sent");
}

// The shortcut press types a lozenge into a text field when it reaches the page, not the
// extension. Only a yes or no leaves the page, never the text.
export async function hasPressTypedText(host: Browser): Promise<boolean> {
  const reply = await evalMain(
    host,
    `(() => {
      const skipped = new Set(["hidden", "checkbox", "radio", "button", "submit", "range"]);
      const fields = [...document.querySelectorAll("input, textarea, [contenteditable]")]
        .filter((field) => !skipped.has(field.type) && field.contentEditable !== "false");
      const texts = fields.map((field) => field.isContentEditable ? field.textContent : field.value);
      return String(texts.some((text) => text.includes("◊")));
    })()`,
  );
  return reply.trim() === "true";
}
