// Reads Meet's captions control and the caption region, with no text sent anywhere but codes.
// Meet refuses captions at times: it disables the button, or says so in the button's own label.
// A hover tooltip shows only under the pointer, so it is kept for the page snapshot only.
import type { HealthReading } from "../shared/call-events";
import type { CaptionSourceState } from "./caption-source";
import { captionsTextCode, captionsUnavailableText, findIconButton, selectors } from "./selectors";

export type ControlKind = "button" | "menu" | "none";

export interface CaptionsControl {
  readonly isFound: boolean;
  readonly isOn: boolean;
  readonly isUnavailable: boolean;
  readonly kind: ControlKind;
  readonly labelCode: string;
  /** The last "captions unavailable" text Meet showed in this call, for the snapshot. */
  readonly tooltip: string | null;
}

export type ControlState = "not_found" | "unavailable" | "on" | "off";

export function controlStateOf(control: CaptionsControl): ControlState {
  if (!control.isFound) return "not_found";
  if (control.isUnavailable) return "unavailable";
  return control.isOn ? "on" : "off";
}

function sayUnavailable(text: string | null | undefined): string | undefined {
  return text && captionsUnavailableText.test(text) ? text.trim() : undefined;
}

export class CaptionsControlReader {
  #unavailableText: string | null = null;

  /** Each call starts with no such text. */
  forget(): void {
    this.#unavailableText = null;
  }

  read(): CaptionsControl {
    const hoverText = [...document.querySelectorAll(selectors.tooltip)]
      .map((tooltip) => sayUnavailable(tooltip.textContent))
      .find((text) => text !== undefined);
    if (hoverText !== undefined) this.#unavailableText = hoverText;
    const onButton = findIconButton(selectors.captionsOnIcon);
    const menuButton = findIconButton(selectors.captionsMenuIcon);
    const button = onButton ?? findIconButton(selectors.captionsOffIcon) ?? menuButton;
    if (!button) {
      return {
        isFound: false,
        isOn: false,
        isUnavailable: false,
        kind: "none",
        labelCode: "none",
        tooltip: this.#unavailableText,
      };
    }
    const describedBy = button.getAttribute("aria-describedby");
    const labels = [
      button.getAttribute("aria-label"),
      button.getAttribute("data-tooltip"),
      button.getAttribute("title"),
      describedBy ? document.getElementById(describedBy)?.textContent : null,
    ];
    const ownText = labels.map(sayUnavailable).find((text) => text !== undefined);
    if (ownText !== undefined) this.#unavailableText = ownText;
    const isDisabled =
      (button instanceof HTMLButtonElement && button.disabled) ||
      button.getAttribute("aria-disabled") === "true";
    const isUnavailable = isDisabled || ownText !== undefined;
    const isMenuOn = button === menuButton && button.getAttribute("aria-pressed") === "true";
    return {
      isFound: true,
      isOn: (onButton !== null || isMenuOn) && !isUnavailable,
      isUnavailable,
      kind: button === menuButton ? "menu" : "button",
      labelCode: captionsTextCode(labels.find((label) => label)),
      tooltip: this.#unavailableText,
    };
  }
}

/** Whether Meet's caption box takes up space on screen. */
function isCaptionBoxShown(): boolean {
  const region = document.querySelector(selectors.captionRegion);
  if (!region) return false;
  const box = region.getBoundingClientRect();
  return box.width > 0 && box.height > 0;
}

const REGION_DEPTH = 5;
const REGION_NODES = 60;

interface RegionShape {
  readonly tag: string;
  readonly text_chars: number;
  readonly role?: string;
  readonly children?: readonly RegionShape[];
  readonly hidden_children?: number;
}

/** The caption region's element tree without its text: tags, roles and text lengths. */
export function describeCaptionRegion(): RegionShape | null {
  const region = document.querySelector(selectors.captionRegion);
  if (!region) return null;
  let nodes = 0;
  const describe = (element: Element, depth: number): RegionShape => {
    nodes += 1;
    const role = element.getAttribute("role");
    const textChars = [...element.childNodes]
      .filter((child) => child.nodeType === Node.TEXT_NODE)
      .reduce((sum, child) => sum + (child.textContent?.length ?? 0), 0);
    const children = [...element.children];
    const base = {
      tag: element.tagName.toLowerCase(),
      text_chars: textChars,
      ...(role ? { role } : {}),
    };
    if (depth < REGION_DEPTH && nodes < REGION_NODES) {
      const shown = children
        .filter(() => nodes < REGION_NODES)
        .map((child) => describe(child, depth + 1));
      return { ...base, children: shown };
    }
    return children.length > 0 ? { ...base, hidden_children: children.length } : base;
  };
  return describe(region, 0);
}

/** The tab's caption health as a `health` line reports it. */
export function healthReading(source: CaptionSourceState, control: CaptionsControl): HealthReading {
  return {
    source: source.source,
    captionsOn: control.isOn,
    captionBoxShown: isCaptionBoxShown(),
    captionsUnavailable: control.isUnavailable,
    captionFramesFailing: source.frames === "failing",
    parseFailures: source.parseFailures,
    detail: source.detail,
  };
}
