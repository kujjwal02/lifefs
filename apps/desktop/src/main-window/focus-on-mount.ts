// Focus for a control that appears in place of the one that had focus, such as the note editor
// that replaces Edit note. Without it, focus falls to the page and the keyboard starts over.
import { type RefObject, useEffect, useRef } from "react";

/**
 * Moves focus to `target` after an action, unless the owner has moved on in the meantime, such
 * as to the search field during a slow request. Focus has not moved on while it is lost (on the
 * page body or on a removed element) or still inside `scope`, where the action started.
 */
export function focusUnlessMoved(target: HTMLElement | null, scope: HTMLElement | null = null) {
  const current = document.activeElement;
  const isLost = current === null || current === document.body || !current.isConnected;
  const isInScope = scope !== null && current !== null && scope.contains(current);
  if (isLost || isInScope) target?.focus();
}

/**
 * A ref whose element takes focus once, when it mounts, by `focusUnlessMoved`. `isWanted` is
 * false where the element also mounts on its own, such as when the page opens. `scope` is where
 * the action that mounts it started.
 */
export function useFocusOnMount<T extends HTMLElement>({
  isWanted = true,
  scope,
}: {
  readonly isWanted?: boolean;
  readonly scope?: RefObject<HTMLElement | null>;
} = {}): RefObject<T | null> {
  const element = useRef<T>(null);
  // Read once: focus is decided when the element appears, not on later renders.
  const isWantedOnMount = useRef(isWanted);
  useEffect(() => {
    if (isWantedOnMount.current) focusUnlessMoved(element.current, scope?.current ?? null);
  }, [scope]);
  return element;
}
