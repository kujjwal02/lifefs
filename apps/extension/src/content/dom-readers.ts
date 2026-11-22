// DOM readers: the caption fallback, the caption box hider and the participant fallback.
//
// The caption reader is adapted from TranscripTonic (MIT), commit
// 0cb5eb5667759cd9cd0bb98d1ce6bdb763a30151: extension/content-scripts/google-meet/index.js,
// transcriptMutationCallbackGoogleMeet, and common-utils.js, startTranscriptMonitor. Licence:
// LICENSE-transcriptonic. Changes: each text change is sent at once as a versioned caption; a
// speaker turn is one utterance; no storage, side panel or telemetry.
import type { RosterParticipant } from "../shared/call-events";
import { HIDE_CAPTIONS_ATTRIBUTE } from "../shared/names";
import type { Reading } from "../shared/page-messages";
import { selectors } from "./selectors";

// Meet trims a long monologue and starts over. A drop this large starts a new turn.
const TRIM_CHARS = 250;
const REGION_CHECK_MS = 2000;

interface Turn {
  readonly element: Element;
  readonly speaker: string;
  readonly utteranceId: string;
  readonly atMs: number;
  version: number;
  text: string;
}

export class DomCaptions {
  // Utterance ids must not repeat after a reload of the same session.
  readonly #pageToken = Math.random().toString(36).slice(2, 8);
  readonly #turnCounts = new Map<string, number>();
  readonly #emit: (reading: Reading) => void;
  readonly #selfName: () => string;
  #observer: MutationObserver | undefined;
  #region: Element | undefined;
  #monitorTimer: ReturnType<typeof setInterval> | undefined;
  #turn: Turn | undefined;

  constructor(emit: (reading: Reading) => void, selfName: () => string) {
    this.#emit = emit;
    this.#selfName = selfName;
  }

  start(): void {
    if (this.#monitorTimer !== undefined) return;
    this.#attach();
    this.#monitorTimer = setInterval(() => {
      this.#attach();
    }, REGION_CHECK_MS);
  }

  stop(): void {
    clearInterval(this.#monitorTimer);
    this.#monitorTimer = undefined;
    this.#observer?.disconnect();
    this.#observer = undefined;
    this.#region = undefined;
    this.#turn = undefined;
  }

  isAttached(): boolean {
    return this.#region !== undefined;
  }

  #attach(): void {
    const node = document.querySelector(selectors.captionRegion);
    if (!node || node === this.#region) return;
    this.#observer?.disconnect();
    this.#region = node;
    this.#turn = undefined;
    this.#observer = new MutationObserver((mutations) => {
      this.#onMutations(mutations);
    });
    this.#observer.observe(node, { childList: true, characterData: true, subtree: true });
  }

  #onMutations(mutations: readonly MutationRecord[]): void {
    for (const mutation of mutations) {
      if (mutation.type !== "characterData") continue;
      const textElement = mutation.target.parentElement;
      const block = textElement?.parentElement;
      // Meet puts controls such as Gemini's "Summarise captions" button among the blocks, so a
      // position counts caption-shaped blocks only. The last two of those hold no caption.
      // Earlier ones get small late corrections that would repeat lines, so only the third from
      // the end counts.
      const blocks = [...(block?.parentElement?.children ?? [])].filter(isCaptionBlock);
      if (!textElement || !block || blocks.at(-3) !== block) continue;
      const label = textElement.previousSibling?.textContent;
      const text = textElement.textContent;
      if (!label || !text) {
        this.#turn = undefined;
        continue;
      }
      // Meet labels the local user "You" in English. The roster name replaces it when known.
      const speaker = label === "You" ? this.#selfName() || label : label;
      const turn = this.#turn;
      if (turn?.element !== textElement || text.length - turn.text.length < -TRIM_CHARS) {
        this.#startTurn(textElement, speaker, text);
      } else {
        this.#updateTurn(turn, text);
      }
    }
  }

  #startTurn(element: Element, speaker: string, text: string): void {
    const count = (this.#turnCounts.get(speaker) ?? 0) + 1;
    this.#turnCounts.set(speaker, count);
    const turn: Turn = {
      element,
      speaker,
      utteranceId: `dom-${this.#pageToken}-${String(count)}`,
      atMs: Date.now(),
      version: 0,
      text: "",
    };
    this.#turn = turn;
    this.#updateTurn(turn, text);
  }

  #updateTurn(turn: Turn, text: string): void {
    if (text === turn.text) return;
    turn.text = text;
    turn.version += 1;
    this.#emit({
      kind: "caption",
      atMs: turn.atMs,
      deviceId: turn.speaker,
      utteranceId: turn.utteranceId,
      version: turn.version,
      speaker: turn.speaker,
      text,
      source: "dom",
    });
  }
}

/**
 * Whether a block is a person's caption and not one of Meet's controls. A control has the same
 * shape: Gemini's "Summarise captions" button is an icon, whose ligature text would read as the
 * speaker, then a label. A caption block holds a name and words, never an icon or a control.
 */
function isCaptionBlock(block: Element): boolean {
  return (
    block.closest(selectors.control) === null &&
    block.querySelector(`${selectors.icon}, ${selectors.control}`) === null
  );
}

/**
 * Keeps Meet's caption box off screen, whichever reader is the source. Meet measures the caption
 * panel once, when captions turn on, and shrinks the video area by that height while they stay
 * on. So a stylesheet hides the panel from its first frame, put in at document_start, and Meet
 * measures 0. Meet keeps writing captions into the hidden region, so the DOM reader still works.
 */
export function installCaptionBoxHider(): (isHiding: boolean) => void {
  const style = document.createElement("style");
  style.textContent = `html[${HIDE_CAPTIONS_ATTRIBUTE}] ${selectors.captionPanel} { display: none !important; }`;
  document.documentElement.append(style);
  const setHiding = (isHiding: boolean) => {
    document.documentElement.toggleAttribute(HIDE_CAPTIONS_ATTRIBUTE, isHiding);
  };
  // On until the app's settings say otherwise.
  setHiding(true);
  return setHiding;
}

/** Participants from the People panel when it is open, else from the video tiles. */
export function readDomRoster(): RosterParticipant[] {
  const byName = new Map<string, RosterParticipant>();
  for (const row of document.querySelectorAll(selectors.peopleRow)) {
    const name = row.getAttribute("aria-label")?.trim();
    if (name) byName.set(name, { device_id: name, name, is_self: false });
  }
  if (byName.size === 0) {
    for (const tile of document.querySelectorAll(selectors.participantTile)) {
      const selfName = tile.querySelector(selectors.selfName)?.getAttribute("data-self-name");
      const name = [selfName, tile.getAttribute("aria-label")].find((value) => value)?.trim() ?? "";
      if (!name) continue;
      const deviceId = tile.getAttribute("data-participant-id") ?? name;
      byName.set(name, { device_id: deviceId || name, name, is_self: Boolean(selfName) });
    }
  }
  return [...byName.values()].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}
