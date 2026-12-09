// The app's call status in session storage: what the toolbar, the popup and the tab video follow.
// The app owns the call state (its detectors read the logs); the worker only keeps the last word.
import {
  type CallStatus,
  type StoredCallStatus,
  storedCallStatusSchema,
} from "../shared/native-messages";
import { CALL_STATUS_KEY, readSessionValue } from "../shared/worker-state";

/** The app sends a status every 5 s while a call wants video. Without one for this long the app
 * is taken as gone, since a stop it sent may be lost and nothing would pair with the frames. */
export const APP_SILENCE_LIMIT_MS = 10_000;

export async function storeCallStatus(calls: readonly CallStatus[]): Promise<void> {
  const stored: StoredCallStatus = { at_ms: Date.now(), calls: [...calls] };
  await chrome.storage.session.set({ [CALL_STATUS_KEY]: stored });
}

export async function readCallStatus(): Promise<StoredCallStatus | undefined> {
  return readSessionValue(CALL_STATUS_KEY, storedCallStatusSchema);
}

/** The app's call of `sessionId`, if its last status names the session. */
export function callOfSession(
  calls: readonly CallStatus[],
  sessionId: string,
): CallStatus | undefined {
  return calls.find((call) => call.session_ids.includes(sessionId));
}

/** Whether the app has been silent past `APP_SILENCE_LIMIT_MS`. No status at all counts as silent. */
export function isAppSilent(status: StoredCallStatus | undefined, nowMs: number): boolean {
  return status === undefined || nowMs - status.at_ms > APP_SILENCE_LIMIT_MS;
}

/** How long until `status` turns silent, or none when it already is. `isAppSilent` holds from
 * 1 ms past the limit, so the wait ends there. */
export function msUntilAppSilent(
  status: StoredCallStatus | undefined,
  nowMs: number,
): number | undefined {
  if (status === undefined || isAppSilent(status, nowMs)) return undefined;
  return status.at_ms + APP_SILENCE_LIMIT_MS + 1 - nowMs;
}

/** The code the app's detectors give a lost extension link (`Problem::code`). */
const LOST_EXTENSION_LINK = "extension_disconnected";

/** The app's current caption problem of `call` as text, or none. The app's lost-link problem is
 * left out: the extension that would show it holds the link, so the text names the wrong side.
 * The popup's Last problems keeps it with its time. */
export function currentProblemText(call: CallStatus | undefined): string | undefined {
  if (call?.state !== "problem" || call.reason === LOST_EXTENSION_LINK) return undefined;
  return call.reason_text;
}

/** The calls of the app's last status, or none while the app is silent: a quit or crashed app
 * leaves its last status in storage, and its problems no longer hold. */
export function liveAppCalls(
  status: StoredCallStatus | undefined,
  nowMs: number,
): readonly CallStatus[] {
  if (status === undefined || isAppSilent(status, nowMs)) return [];
  return status.calls;
}

/** The sessions the app wants tab video of, or none while the app is silent. */
export async function videoWantedSessionIds(nowMs: number): Promise<ReadonlySet<string>> {
  const calls = liveAppCalls(await readCallStatus(), nowMs);
  return new Set(
    calls.filter((call) => call.is_video_wanted).flatMap((call) => call.session_ids),
  );
}
