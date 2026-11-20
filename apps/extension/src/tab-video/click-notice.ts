// The notice that a Meet tab's video waits for the user, and the shortcut that answers it. Chrome
// hands out a tab's stream only after an invocation of the extension on that tab; a press of the
// extension's shortcut is one, as is a click on its icon or menu entry.
import type { TabCapture } from "./capture-rules";

/** The manifest's `commands` entry. */
export const RECORD_TAB_COMMAND = "record-tab-video";
const NOTICE_ID = "lifefs-meet-video-needs-click";

/** Shows the notice when the capture comes to wait for a click, and clears it when it leaves. */
export async function followClickNotice(before: TabCapture, after: TabCapture): Promise<void> {
  const wasWaiting = before.kind === "needs_click";
  const isWaiting = after.kind === "needs_click";
  // The notice only helps: a failed one must not stop the capture's effects that follow.
  try {
    if (isWaiting && !wasWaiting) await showNotice();
    if (wasWaiting && !isWaiting) await chrome.notifications.clear(NOTICE_ID);
  } catch (error) {
    console.warn("lifefs-meet video: click notice failed:", String(error));
  }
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
