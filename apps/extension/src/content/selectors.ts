// Every DOM selector the extension uses, in one table. Roles, aria attributes, data attributes and
// Material icon names hold across Meet builds; generated class names do not. Icon names are
// ligature text inside an <i> and do not change with the UI language.
// Adapted from TranscripTonic (MIT, commit 0cb5eb5): see LICENSE-transcriptonic.

import type { ClickTarget } from "./call-exit";

export const selectors = {
  /** Icon text of the Leave call button. Its presence means the page is in a call. */
  leaveCallIcon: "call_end",
  /** Icon text of the captions button while captions are off, and while they are on. */
  captionsOffIcon: "closed_caption_off",
  captionsOnIcon: "closed_caption",
  /** The "Captions and translation" button some accounts get. aria-pressed says on or off. */
  captionsMenuIcon: "translate_cc",
  /** Meet's hover tooltips. */
  tooltip: '[role="tooltip"]',
  /** Elements that hold icon ligatures. */
  icon: "i.google-symbols, i.material-icons-extended, i.material-symbols-outlined, i[aria-hidden='true']",
  /** Elements a person presses. */
  control: "button, [role='button']",
  /**
   * The caption region. Its children are speaker blocks: a name node, then a text node. Meet also
   * puts controls in it, such as Gemini's "Summarise captions" button.
   */
  captionRegion: 'div[role="region"][tabindex="0"], div[role="region"][aria-label="Captions"]',
  /** The caption panel. Meet sizes the video area by this element's height. */
  captionPanel:
    'div:has(> div > div > div[role="region"]:is([tabindex="0"], [aria-label="Captions"]))',
  /** People panel rows, when the user has the panel open. */
  peopleRow: '[role="list"] [role="listitem"][aria-label]',
  /** Video tiles. data-self-name is set on the local user's tile. */
  participantTile: "[data-participant-id]",
  selfName: "[data-self-name]",
  meetingTitle: "[data-meeting-title]",
} as const;

/** The English text Meet shows on a disabled captions button. Other languages rely on disabled. */
export const captionsUnavailableText = /captions (are )?(temporarily )?unavailable/i;

/** Codes for the English texts on Meet's captions control. Telemetry never sends Meet's text. */
const captionsControlTexts: readonly { readonly pattern: RegExp; readonly code: string }[] = [
  { pattern: /^turn on captions/i, code: "turn_on_captions" },
  { pattern: /^turn off captions/i, code: "turn_off_captions" },
  { pattern: /captions (are )?temporarily unavailable/i, code: "captions_temporarily_unavailable" },
  { pattern: /captions (are )?unavailable/i, code: "captions_unavailable" },
  { pattern: /^captions and translation/i, code: "captions_and_translation" },
];

/** "none" for no text, "unknown" for a text not in the table. */
export function captionsTextCode(text: string | null | undefined): string {
  const trimmed = text?.trim() ?? "";
  if (trimmed === "") return "none";
  return captionsControlTexts.find(({ pattern }) => pattern.test(trimmed))?.code ?? "unknown";
}

/** The button (or role=button element) that holds the icon with this exact text. */
export function findIconButton(iconText: string): HTMLElement | null {
  for (const icon of document.querySelectorAll(selectors.icon)) {
    if (icon.textContent.trim() !== iconText) continue;
    const button = icon.closest<HTMLElement>(selectors.control);
    if (button) return button;
  }
  return null;
}

/**
 * Where a click landed, for the call's end. A click inside a dialog that opened after the Leave
 * press (`atLeave` holds the dialogs shown then), the host's "End call for everyone" choice, keeps
 * the press: its buttons carry no leave icon.
 */
export function clickTarget(
  target: EventTarget | null,
  atLeave: ReadonlySet<Element>,
): ClickTarget {
  if (isLeaveCallPress(target)) return "leave";
  const dialog = target instanceof Element ? target.closest(DIALOG) : null;
  return dialog !== null && !atLeave.has(dialog) ? "dialog" : "other";
}

const DIALOG = "[role='dialog'], [role='alertdialog']";

/**
 * The dialogs the page shows now. A dialog node Meet keeps mounted but hidden renders no box, so it
 * does not count.
 */
export function shownDialogs(): ReadonlySet<Element> {
  return new Set(
    [...document.querySelectorAll(DIALOG)].filter((dialog) => dialog.getClientRects().length > 0),
  );
}

/**
 * Whether the page shows a dialog that `atLeave` (the dialogs shown at the Leave press) lacks: the
 * host's "End call for everyone" choice that Leave opens. Meet's markup names that dialog only in
 * the UI language, so the dialog is known by when it opened. One open before the press, such as
 * a settings dialog, does not keep the press.
 */
export function isLeaveDialogShown(atLeave: ReadonlySet<Element>): boolean {
  return [...shownDialogs()].some((dialog) => !atLeave.has(dialog));
}

/**
 * Whether a click landed on the Leave call button. Only a press is a person leaving: the button
 * also vanishes while Meet shows a lost connection or ends the meeting itself.
 */
function isLeaveCallPress(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const button = target.closest(selectors.control);
  if (!button) return false;
  return [...button.querySelectorAll(selectors.icon)].some(
    (icon) => icon.textContent.trim() === selectors.leaveCallIcon,
  );
}
