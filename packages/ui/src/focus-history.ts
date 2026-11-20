// The elements that had focus most recently. A dialog that opens from a menu item or a list
// option opens after that item is gone, so the element focused at open is the page. Closing the
// dialog walks back to the newest element still on the page, such as the menu's trigger.
// Radix keeps no such history: it returns focus only to a `Dialog.Trigger`.
import { type PointerEvent, useEffect } from "react";

const HISTORY_SIZE = 16;
const recent: WeakRef<HTMLElement>[] = [];

function remember(event: FocusEvent) {
  if (!(event.target instanceof HTMLElement)) return;
  recent.push(new WeakRef(event.target));
  if (recent.length > HISTORY_SIZE) recent.shift();
}

/** Records focus for the app's lifetime. UiProvider calls it once at the root. */
export function useFocusHistory() {
  useEffect(() => {
    document.addEventListener("focusin", remember, true);
    return () => {
      document.removeEventListener("focusin", remember, true);
    };
  }, []);
}

/** The newest focused element that is still on the page and outside `closing`. */
export function lastFocusedOnPage(closing: Element | null): HTMLElement | null {
  for (let index = recent.length - 1; index >= 0; index -= 1) {
    const element = recent[index]?.deref();
    if (element?.isConnected === true && closing?.contains(element) !== true) return element;
  }
  return null;
}

/**
 * Focuses a menu or select trigger on a mouse press. Radix keeps focus off the trigger when a
 * pointer opens it, so the history never holds it, and a dialog opened from the menu would
 * return focus to the control before it.
 */
export function focusOnPress(event: PointerEvent<HTMLElement>) {
  event.currentTarget.focus({ preventScroll: true });
}
