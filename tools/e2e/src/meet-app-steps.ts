import { sleep, step, until } from "./log";
import { type BrowserDevTools, TabDevTools } from "./devtools";
import type { Browser } from "./patchrome";
import type { ChatSend } from "./meet-app-checks";

// Browser steps that only the own-app run needs. They run on the host, which has the lifefs
// extension, and on the bot, which sends the chat line.

const POPUP_OPEN_MS = 10_000;
const CHAT_POSTED_MS = 15_000;
const RESUME_GAP_MS = 10_000;

export async function sendChat(
  sender: Browser,
  senderTab: TabDevTools,
  text: string,
): Promise<ChatSend> {
  await until("the sender opens the chat panel", 30_000, async () => {
    if (await sender.find(/^Chat with everyone$/))
      return sender.clickIfShown(/^Chat with everyone$/);
    return (await sender.find(/^Close$/, ["button"])) ?? undefined;
  });
  await until("the sender sees the chat box", 30_000, async () =>
    sender.find(/message/i, ["textbox"]),
  );
  // Trusted key input over DevTools types the line as a person does, in the tab the check reads.
  const fillStartedAtUtc = new Date().toISOString();
  const isFocused = await senderTab.evaluateAsGesture(
    `(() => {
      const box = [...document.querySelectorAll("textarea")]
        .find((field) => /message/i.test(field.getAttribute("aria-label") ?? field.placeholder));
      box?.focus();
      return box !== undefined && document.activeElement === box;
    })()`,
  );
  if (isFocused !== true) throw new Error("the chat box took no focus");
  await senderTab.insertText(text);
  await senderTab.pressEnter();
  const sentAtUtc = new Date().toISOString();
  // Without this, a line Meet never posted reads later as a line the extension missed. The
  // message list is page text; the chat box's own value is not. `patchrome eval` read no such
  // text on the same page, so the check runs in the tab the line was typed in.
  await until("Meet shows the chat line as sent", CHAT_POSTED_MS, async () => {
    const isShown = await senderTab.evaluateAsGesture(
      `document.body.textContent.includes(${JSON.stringify(text)})`,
    );
    return isShown === true;
  });
  step(
    `chat fill and Enter took ${String(Date.parse(sentAtUtc) - Date.parse(fillStartedAtUtc))} ms`,
  );
  return { fillStartedAtUtc, sentAtUtc, text };
}

// Opens the extension's toolbar popup over the active tab, as a click on its icon does. A popup
// page opened in a tab has a sender tab, and the worker refuses Stop and Resume from it.
async function openToolbarPopup(
  devtools: BrowserDevTools,
  meetTab: TabDevTools,
  extensionId: string,
): Promise<TabDevTools> {
  const origin = `chrome-extension://${extensionId}/`;
  const popupUrl = `${origin}popup/popup.html`;
  // A popup page already open, such as one in a tab, is not the toolbar popup.
  const earlierPopups = await TabDevTools.targetIds(devtools, "page", popupUrl);
  const worker = await TabDevTools.attachFirst(devtools, "service_worker", origin);
  if (!worker) throw new Error(`the extension ${extensionId} has no running worker`);
  await meetTab.bringToFront();
  try {
    await worker.evaluateAsGesture("chrome.action.openPopup()");
  } finally {
    await worker.detach();
  }
  return until("the toolbar popup opens", POPUP_OPEN_MS, () =>
    TabDevTools.attachFirst(devtools, "page", popupUrl, earlierPopups),
  );
}

// Clicks the popup's button labelled `label` once the popup shows it.
async function pressPopupButton(popup: TabDevTools, label: "Stop" | "Resume"): Promise<void> {
  await until(`the popup shows ${label}`, POPUP_OPEN_MS, async () => {
    const pressed = await popup.evaluateAsGesture(
      `(() => {
        const button = [...document.querySelectorAll("button")]
          .find((candidate) => candidate.textContent?.trim() === ${JSON.stringify(label)});
        button?.click();
        return button !== undefined;
      })()`,
    );
    return pressed === true;
  }).catch(async (error: unknown) => {
    const shown = await popup.evaluateAsGesture("document.body.textContent.slice(0, 400)");
    throw new Error(
      `${error instanceof Error ? error.message : String(error)}; popup: ${String(shown)}`,
    );
  });
}

// Stop, wait, resume, as a user does in the toolbar popup over the Meet tab. Opening the popup
// also grants the tab's video stream, which the shortcut check below does not need.
export async function stopThenResume(
  devtools: BrowserDevTools,
  meetTab: TabDevTools,
  extensionId: string,
): Promise<void> {
  const popup = await openToolbarPopup(devtools, meetTab, extensionId);
  await pressPopupButton(popup, "Stop");
  step("popup Stop pressed");
  await sleep(RESUME_GAP_MS);
  await pressPopupButton(popup, "Resume");
  step("popup Resume pressed");
  // The popup can close before this call answers, so its session may be gone already.
  await popup.evaluateAsGesture("window.close()").catch(() => undefined);
}

// The shortcut press types a lozenge into a text field when it reaches the page, not the
// extension. Only a yes or no leaves the page, never the text.
export async function hasPressTypedText(meetTab: TabDevTools): Promise<boolean> {
  const reply = await meetTab.evaluateAsGesture(
    `(() => {
      const skipped = new Set(["hidden", "checkbox", "radio", "button", "submit", "range"]);
      const fields = [...document.querySelectorAll("input, textarea, [contenteditable]")]
        .filter((field) => !skipped.has(field.type) && field.contentEditable !== "false");
      const texts = fields.map((field) => field.isContentEditable ? field.textContent : field.value);
      return texts.some((text) => text.includes("◊"));
    })()`,
  );
  return reply === true;
}
