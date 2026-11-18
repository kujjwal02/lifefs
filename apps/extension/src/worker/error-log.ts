// The last faults the worker saw, for the popup's debug report. Session storage, so it clears
// when the browser quits.
import { ERROR_KINDS_KEY, type ErrorRecord, errorRecordsSchema } from "../shared/worker-state";

const KEPT_ERRORS = 20;

export async function noteError(fault: Omit<ErrorRecord, "at_ms">): Promise<void> {
  const stored = await chrome.storage.session.get(ERROR_KINDS_KEY);
  const parsed = errorRecordsSchema.safeParse(stored[ERROR_KINDS_KEY]);
  const earlier = parsed.success ? parsed.data : [];
  const records = [...earlier, { ...fault, at_ms: Date.now() }].slice(-KEPT_ERRORS);
  await chrome.storage.session.set({ [ERROR_KINDS_KEY]: records });
}
