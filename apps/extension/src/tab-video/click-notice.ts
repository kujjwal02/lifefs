// The notice that a Meet tab's video waits for the user, and the shortcut that answers it. Chrome
// hands out a tab's stream only after an invocation of the extension on that tab; a press of the
// extension's shortcut is one, as is a click on its icon or menu entry.
//
// A notification shown while the tab's one captions press is due keeps the press from reaching
// Meet (decision 91). So the notice waits until that press is over: the tab's captions flow, or
// they have a problem, which a call with no caption source gets within about 20 s. The toolbar
// badge shows the wait at once. The notice shows once per wait the user has not yet answered in a
// tab and session.
import { z } from "zod";
import type { CaptionLook } from "../shared/tab-messages";
import { readSessionValue, VIDEO_CAPTURE_KEY } from "../shared/worker-state";
import { captionLookOf, readCaptionLooks } from "../worker/caption-looks";
import { type CaptureTarget, type TabCapture, tabCaptureSchema } from "./capture-rules";

/** The manifest's `commands` entry the user presses: it arms a waiting capture, or stops and
 * resumes (`planShortcut`). */
export const RECORD_TAB_COMMAND = "record-tab-video";
/**
 * The manifest's `commands` entry the desktop presses (decision 91). It only arms a waiting
 * capture, so a stale or raced press can never stop or resume a recording.
 */
export const ARM_TAB_VIDEO_COMMAND = "arm-tab-video";
const NOTICE_ID = "lifefs-meet-video-needs-click";
/** The tab and session the notice last showed for, in session storage. */
const NOTICED_KEY = "video_click_noticed";
const noticedSchema = z.object({ tabId: z.number(), sessionId: z.string() });

/** Shows the notice when the capture waits for a click and its captions press is over, and
 * clears it when the capture leaves the wait. */
export async function followClickNotice(before: TabCapture, after: TabCapture): Promise<void> {
  // The notice only helps: a failed one must not stop the capture's effects that follow.
  try {
    if (after.kind === "needs_click") await showWhenPressOver(after.target);
    else if (before.kind === "needs_click") {
      await chrome.notifications.clear(NOTICE_ID);
      if (isAnsweredWait(after)) await chrome.storage.session.remove(NOTICED_KEY);
    }
  } catch (error) {
    console.warn("lifefs-meet video: click notice failed:", String(error));
  }
}

/** Shows the notice a waiting capture held back. The worker calls it when a tab's caption look
 * changes, since that can end the captions press. */
export async function settleClickNotice(): Promise<void> {
  try {
    const capture = await readSessionValue(VIDEO_CAPTURE_KEY, tabCaptureSchema);
    if (capture?.kind === "needs_click") await showWhenPressOver(capture.target);
  } catch (error) {
    console.warn("lifefs-meet video: click notice failed:", String(error));
  }
}

/** Whether a capture that left the wait did so on the user's click. A later wait in the same
 * session, after a Stop and Resume, then needs the notice again; a wait that ended without a
 * click keeps its notice spent. */
function isAnsweredWait(after: TabCapture): boolean {
  switch (after.kind) {
    case "starting":
    case "recording":
      return true;
    case "needs_click":
    case "failed":
    case "idle":
      return false;
  }
}

function isCaptionPressOver(look: CaptionLook | undefined): boolean {
  switch (look?.kind) {
    case undefined:
    case "waiting":
      return false;
    case "flowing":
    case "problem":
      return true;
  }
}

async function showWhenPressOver(target: CaptureTarget): Promise<void> {
  const look = captionLookOf(await readCaptionLooks(), target.tabId, target.sessionId);
  if (!isCaptionPressOver(look)) return;
  const noticed = await readSessionValue(NOTICED_KEY, noticedSchema);
  if (noticed?.tabId === target.tabId && noticed.sessionId === target.sessionId) return;
  await chrome.storage.session.set({
    [NOTICED_KEY]: { tabId: target.tabId, sessionId: target.sessionId },
  });
  await showNotice();
}

async function showNotice(): Promise<void> {
  const commands = await chrome.commands.getAll();
  const shortcut = commands.find((command) => command.name === RECORD_TAB_COMMAND)?.shortcut;
  // The user can unset the shortcut in chrome://extensions/shortcuts; then only the click is left.
  const press = shortcut === undefined || shortcut === "" ? "" : `, or press ${shortcut} there`;
  await chrome.notifications.create(NOTICE_ID, {
    type: "basic",
    iconUrl: "icons/extension-128.png",
    title: "lifefs is not recording this call's video",
    message: `Click the lifefs icon on the Meet tab${press}, to record its video.`,
  });
}
