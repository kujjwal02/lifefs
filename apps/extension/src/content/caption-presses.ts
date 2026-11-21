// The caption press policy, a part of the caption source step. Pure. Meet streams nothing on the
// caption channels until a press of its captions control asks, and it sometimes ignores a press,
// so the step presses up to a set, then reopens the channels and presses again. This module owns
// the press state, its transitions and its rules. `caption-source.ts` holds the state, resets it
// to `noPresses` at a call start, and applies `handOver` when the turn-on notice shows.
import type { CaptionFact, CaptionSourceState, TickFact } from "./caption-source";

/** A press still unanswered this long after is treated as ignored. */
const PRESS_ANSWER_MS = 45_000;
/** Presses per set of caption channels, the first included. */
export const CAPTION_PRESSES = 3;
/** Channel reopens per call, after a full set of unanswered presses. */
const CHANNEL_REOPENS = 2;

/** Presses on the current caption channels. Once the page asks the user, pressing ends for the
 * call: a press of the policy could stop the stream the user's own press started. */
type Presses =
  | { readonly kind: "none" }
  | { readonly kind: "pressed"; readonly count: number; readonly lastAtMs: number }
  | { readonly kind: "handed_over"; readonly count: number };

export interface PressState {
  readonly presses: Presses;
  /** Channel reopens in this call. */
  readonly channelReopens: number;
}

export const noPresses: PressState = { presses: { kind: "none" }, channelReopens: 0 };

/** The facts that move the press state: the content script's report of a press or a reopen. */
type PressFact = Extract<CaptionFact, { kind: "captions_requested" | "channels_reopen_requested" }>;

/** The press state after `fact`. */
export function stepPresses(state: PressState, fact: PressFact): PressState {
  switch (fact.kind) {
    case "captions_requested": {
      const count = countOf(state.presses) + 1;
      return { ...state, presses: { kind: "pressed", count, lastAtMs: fact.atMs } };
    }
    case "channels_reopen_requested":
      return { channelReopens: state.channelReopens + 1, presses: { kind: "none" } };
  }
}

function countOf(presses: Presses): number {
  switch (presses.kind) {
    case "none":
      return 0;
    case "pressed":
    case "handed_over":
      return presses.count;
  }
}

function isPressingOver(state: CaptionSourceState): boolean {
  return (
    state.channels.kind === "closed" ||
    state.source === "channel" ||
    state.controlAnswer !== "none" ||
    state.press.presses.kind === "handed_over"
  );
}

/** Ends pressing for the call: the page now asks the user, and a stop does not undo that. */
export function handOver(state: PressState): PressState {
  return { ...state, presses: { kind: "handed_over", count: countOf(state.presses) } };
}

/** A press went out and Meet may still answer it: the control reads on about 30 s later. */
export function isPressAnswerPending(state: CaptionSourceState, atMs: number): boolean {
  return (
    state.press.presses.kind === "pressed" && atMs - state.press.presses.lastAtMs < PRESS_ANSWER_MS
  );
}

export function isCaptionsRequestDue(state: CaptionSourceState, fact: CaptionFact): boolean {
  // Before the hook's channels open, a press would turn Meet's caption box on.
  // A disabled control ignores a press, and the press would use up one of the set.
  if (fact.kind !== "tick" || fact.isCaptionsUnavailable || isPressingOver(state)) return false;
  switch (state.press.presses.kind) {
    case "none":
      return true;
    case "pressed":
      return (
        state.press.presses.count < CAPTION_PRESSES &&
        fact.atMs - state.press.presses.lastAtMs >= PRESS_ANSWER_MS
      );
    case "handed_over":
      return false;
  }
}

// Only the "Captions and translation" control reads on reliably. The older button stayed off in
// every call that streamed captions, so a silent call there would look like this failure.
export function isChannelsReopenDue(state: CaptionSourceState, fact: CaptionFact): boolean {
  if (fact.kind !== "tick" || !fact.isMenuControl || isPressingOver(state)) return false;
  return state.press.channelReopens < CHANNEL_REOPENS && isPressSetSpent(state, fact.atMs);
}

/** Every press on the current caption channels went out and had its time to answer. */
function isPressSetSpent(state: CaptionSourceState, atMs: number): boolean {
  return (
    state.press.presses.kind === "pressed" &&
    state.press.presses.count >= CAPTION_PRESSES &&
    atMs - state.press.presses.lastAtMs >= PRESS_ANSWER_MS
  );
}

// Spent only on the "Captions and translation" control, as for reopens: the older button stays
// off in calls that stream captions, and a press by hand there would stop the stream.
export function isPressingSpent(state: CaptionSourceState, fact: TickFact): boolean {
  if (state.press.presses.kind === "handed_over") return true;
  return (
    fact.isMenuControl &&
    state.controlAnswer === "none" &&
    state.press.channelReopens >= CHANNEL_REOPENS &&
    isPressSetSpent(state, fact.atMs)
  );
}

/** The presses made on the current set of caption channels. */
export function pressCount(state: CaptionSourceState): number {
  return countOf(state.press.presses);
}
