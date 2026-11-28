// The zone the popup shows times in: the server's, which the desktop caches and the host sends in
// `settings` (decision 127). Until the worker first hears from the app, UTC.

/** The zone before the worker has heard from the app, and after it sent one this browser lacks. */
export const UTC_ZONE = "UTC";

/** Whether this browser's zone database knows `name`. Intl refuses an unknown zone. */
export function isKnownZone(name: string): boolean {
  try {
    new Intl.DateTimeFormat("en-GB", { timeZone: name });
    return true;
  } catch {
    return false;
  }
}
