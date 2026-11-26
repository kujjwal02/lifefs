// Each Meet tab's caption look, as the tab last posted it, for the toolbar badge. Session storage,
// so a restarted worker still has it and a browser restart clears it.
import { z } from "zod";
import { readSessionValue } from "../shared/worker-state";
import { type CaptionLook, captionLookSchema } from "../shared/tab-messages";

const CAPTION_LOOKS_KEY = "caption_looks";

const captionLooksSchema = z.record(z.string(), captionLookSchema);
export type CaptionLooks = z.infer<typeof captionLooksSchema>;

export async function readCaptionLooks(): Promise<CaptionLooks> {
  return (await readSessionValue(CAPTION_LOOKS_KEY, captionLooksSchema)) ?? {};
}

/** Stores the tab's look. Returns whether it changed, so the caller redraws the toolbar. */
export async function noteCaptionLook(tabId: number, look: CaptionLook): Promise<boolean> {
  const looks = await readCaptionLooks();
  if (JSON.stringify(looks[String(tabId)]) === JSON.stringify(look)) return false;
  await chrome.storage.session.set({ [CAPTION_LOOKS_KEY]: { ...looks, [String(tabId)]: look } });
  return true;
}

/** The tab closed, so its look is nobody's. */
export async function forgetCaptionLook(tabId: number): Promise<void> {
  const looks = await readCaptionLooks();
  if (!(String(tabId) in looks)) return;
  const kept = Object.fromEntries(Object.entries(looks).filter(([id]) => id !== String(tabId)));
  await chrome.storage.session.set({ [CAPTION_LOOKS_KEY]: kept });
}
