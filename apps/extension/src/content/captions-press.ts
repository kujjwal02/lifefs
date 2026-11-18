// Presses Meet's captions control when the caption source policy says a press is due, and asks
// the page hook to reopen its caption channels. Never touches the caption language. Notes each
// press and each control change as a telemetry event, with codes only, never Meet's text.
import type { TelemetryAttributes, TelemetryEvent } from "../shared/page-messages";
import { postToPage } from "../shared/page-messages";
import { type CaptionsControl, controlStateOf } from "./captions-control";
import { findIconButton, selectors } from "./selectors";

// Telemetry sends these tag names as they are, and "other" or "none" for the rest.
const PRESS_ACTIVE_ELEMENTS = new Set(["body", "button", "div", "iframe", "input", "textarea"]);
// Events held while the tab has no call: the hook opens its channels a moment before the call
// controls show.
const MAX_HELD_EVENTS = 200;

/** A press as the debug snapshot shows it. */
export interface CaptionsPress {
  readonly at: string;
  readonly is_shortcut: boolean;
  readonly reason: "first" | "retry";
  readonly control_state_before: string;
  readonly has_focus: boolean;
  readonly is_visible: boolean;
}

/** Telemetry events not yet sent, from the hook and from this script. No page text. */
export class HeldTelemetry {
  #events: TelemetryEvent[] = [];

  note(name: string, attributes: TelemetryAttributes): void {
    this.add([{ at_ms: Date.now(), name, attributes }]);
  }

  add(events: readonly TelemetryEvent[]): void {
    for (const event of events) {
      if (this.#events.length >= MAX_HELD_EVENTS) return;
      this.#events.push(event);
    }
  }

  take(): TelemetryEvent[] {
    const events = this.#events;
    this.#events = [];
    return events;
  }
}

function activeElementCode(): string {
  const tag = document.activeElement?.tagName.toLowerCase();
  if (tag === undefined) return "none";
  return PRESS_ACTIVE_ELEMENTS.has(tag) ? tag : "other";
}

// Meet's C shortcut toggles captions behind the "Captions and translation" popup.
function pressShortcut(): boolean {
  let isDefaultPrevented = false;
  for (const type of ["keydown", "keyup"]) {
    const init = { key: "c", code: "KeyC", keyCode: 67, bubbles: true, cancelable: true };
    const isDispatchedPlainly = document.body.dispatchEvent(new KeyboardEvent(type, init));
    if (type === "keydown") isDefaultPrevented = !isDispatchedPlainly;
  }
  return isDefaultPrevented;
}

export class CaptionsPresser {
  readonly #telemetry: HeldTelemetry;
  presses: CaptionsPress[] = [];
  channelReopens = 0;
  #lastControl: { state: string; kind: string; labelCode: string } | undefined;

  constructor(telemetry: HeldTelemetry) {
    this.#telemetry = telemetry;
  }

  /** A new call: no presses yet. */
  reset(): void {
    this.presses = [];
    this.channelReopens = 0;
    this.#lastControl = undefined;
  }

  /** Presses Meet's control. Returns whether a press was made. */
  press(nowMs: number, control: CaptionsControl): boolean {
    // Read before the press: the dispatch could change them.
    const hasFocus = document.hasFocus();
    const isVisible = document.visibilityState === "visible";
    const button = findIconButton(selectors.captionsOffIcon);
    if (button) {
      this.#notePress(nowMs, control, { isShortcut: false, hasFocus, isVisible }, {});
      button.click();
      return true;
    }
    const menuButton = findIconButton(selectors.captionsMenuIcon);
    if (menuButton?.getAttribute("aria-pressed") !== "false") return false;
    const activeElement = activeElementCode();
    const isKeyDefaultPrevented = pressShortcut();
    this.#notePress(
      nowMs,
      control,
      { isShortcut: true, hasFocus, isVisible },
      {
        "meet.caption.press.is_key_default_prevented": isKeyDefaultPrevented,
        "meet.caption.press.active_element": activeElement,
      },
    );
    return true;
  }

  /** Meet took no press on these channels. New channels open after Meet's own. */
  reopenChannels(): void {
    this.channelReopens += 1;
    this.#telemetry.note("meet.caption.channels.reopen", {
      "meet.caption.channels.reopen_number": this.channelReopens,
    });
    postToPage({ t: "reopen_caption_channels" });
  }

  noteControl(control: CaptionsControl, noticeCode: string): void {
    const now = {
      state: controlStateOf(control),
      kind: control.kind,
      labelCode: control.labelCode,
    };
    const last = this.#lastControl;
    const isSame =
      last?.state === now.state && last.kind === now.kind && last.labelCode === now.labelCode;
    if (isSame) return;
    this.#telemetry.note("meet.caption.control.changed", {
      "meet.caption.control.state": now.state,
      "meet.caption.control.state_before": last?.state ?? "none",
      "meet.caption.control.kind": now.kind,
      "meet.caption.control.label": now.labelCode,
      "meet.caption.control.notice": noticeCode,
    });
    this.#lastControl = now;
  }

  #notePress(
    nowMs: number,
    control: CaptionsControl,
    facts: {
      readonly isShortcut: boolean;
      readonly hasFocus: boolean;
      readonly isVisible: boolean;
    },
    keyOutcome: TelemetryAttributes,
  ): void {
    const press: CaptionsPress = {
      at: new Date(nowMs).toISOString(),
      is_shortcut: facts.isShortcut,
      reason: this.presses.length === 0 ? "first" : "retry",
      control_state_before: controlStateOf(control),
      has_focus: facts.hasFocus,
      is_visible: facts.isVisible,
    };
    this.presses.push(press);
    this.#telemetry.note("meet.caption.press", {
      "meet.caption.press.kind": facts.isShortcut ? "shortcut" : "click",
      "meet.caption.press.reason": press.reason,
      "meet.caption.press.has_focus": press.has_focus,
      "meet.caption.press.is_visible": press.is_visible,
      "meet.caption.control.state_before": press.control_state_before,
      "meet.caption.control.kind": control.kind,
      "meet.caption.press.number": this.presses.length,
      ...keyOutcome,
    });
  }
}
