// The app's caption problem as the toolbar and the popup show it. Both read it, so it sits in
// shared and the popup imports nothing from the worker.
import type { CallStatus } from "./native-messages";

/** The code the app's detectors give a lost extension link (`Problem::code`). */
const LOST_EXTENSION_LINK = "extension_disconnected";

/** The app's current caption problem of `call` as text, or none. The app's lost-link problem is
 * left out: the extension that would show it holds the link, so the text names the wrong side.
 * The popup's Last problems keeps it with its time. */
export function currentProblemText(call: CallStatus | undefined): string | undefined {
  if (call?.state !== "problem" || call.reason === LOST_EXTENSION_LINK) return undefined;
  return call.reason_text;
}
