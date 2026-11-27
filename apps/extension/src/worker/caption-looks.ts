// Each Meet tab's caption look, as the tab last posted it, with the session it was posted for, for
// the toolbar badge. A new call in the same tab shows no look of the last one. Session storage,
// so a restarted worker still has it and a browser restart clears it.
import { z } from "zod";
import { readSessionValue } from "../shared/worker-state";
import { type CaptionLook, captionLookSchema } from "../shared/tab-messages";

const CAPTION_LOOKS_KEY = "caption_looks";

const sessionLookSchema = z.object({ session_id: z.string(), look: captionLookSchema });
const captionLooksSchema = z.record(z.string(), sessionLookSchema);
export type CaptionLooks = z.infer<typeof captionLooksSchema>;

export async function readCaptionLooks(): Promise<CaptionLooks> {
  return (await readSessionValue(CAPTION_LOOKS_KEY, captionLooksSchema)) ?? {};
}

/** The look `tabId` last posted for `sessionId`, or undefined when it posted none for it. */
export function captionLookOf(
  looks: CaptionLooks,
  tabId: number,
  sessionId: string,
): CaptionLook | undefined {
  const posted = looks[String(tabId)];
  return posted?.session_id === sessionId ? posted.look : undefined;
}

/** Stores the tab's look for its session. Returns whether it changed, so the caller redraws the
 * toolbar. */
export async function noteCaptionLook(
  tabId: number,
  sessionId: string,
  look: CaptionLook,
): Promise<boolean> {
  const looks = await readCaptionLooks();
  const posted = { session_id: sessionId, look };
  if (JSON.stringify(looks[String(tabId)]) === JSON.stringify(posted)) return false;
  await chrome.storage.session.set({ [CAPTION_LOOKS_KEY]: { ...looks, [String(tabId)]: posted } });
  return true;
}

/** The tab closed, so its look is nobody's. */
export async function forgetCaptionLook(tabId: number): Promise<void> {
  const looks = await readCaptionLooks();
  if (!(String(tabId) in looks)) return;
  const kept = Object.fromEntries(Object.entries(looks).filter(([id]) => id !== String(tabId)));
  await chrome.storage.session.set({ [CAPTION_LOOKS_KEY]: kept });
}
