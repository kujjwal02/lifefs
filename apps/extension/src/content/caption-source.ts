// Caption source policy: picks the channel reader or the DOM reader from timestamped facts. Pure:
// no DOM, no chrome.*, no clock. The content script feeds facts to `decide`, keeps the returned
// state, starts or stops the DOM reader to match the source, and presses Meet's captions control
// when a press is due.
//
// Meet streams nothing on the caption channels until something asks for captions. A press of
// Meet's captions control asks. On the hook's channels Meet renders no caption box, and the
// control reads on about 30 s later. A second press stops the stream, so the policy presses again
// only while the control has not read on since the last press. Meet sometimes ignores a press:
// the control never reads on. A call nobody speaks in also gets no caption, so only the control
// tells the two apart. When presses and reopens are spent, the call has no caption from any
// reader for 2 min, or Meet refuses captions, the step asks the page to show a notice
// (`caption-notice.ts`).
import type { ReadSource } from "../gen/ReadSource";
import type { CaptionSource } from "../shared/call-events";
import { type CaptionNotice, type NoticeAction, noNotice, stepNotice } from "./caption-notice";
import {
  isCaptionsRequestDue,
  handOver,
  isChannelsReopenDue,
  isPressAnswerPending,
  isPressingSpent,
  pressCount,
} from "./caption-presses";

/** The DOM reader starts when no caption arrives this long after the caption channels open. */
const CAPTION_WAIT_MS = 20_000;
/** A disabled captions control this soon after the page started is Meet still loading. */
const CONTROL_LOAD_MS = 20_000;
/**
 * A recorded call this long past its start with no caption from either reader, and the control
 * not on, has no captions whatever the channels did: the hook may never have opened them. It
 * covers the wait for the channels and two presses with their 45 s answer windows. The rule also
 * waits while a press may still be answered, so a late answer never meets a press by hand.
 */
const CAPTIONS_ABSENT_MS = 120_000;

export type CaptionFact =
  | { readonly kind: "call_began"; readonly atMs: number }
  | { readonly kind: "call_ended" }
  | { readonly kind: "session_dropped" }
  | { readonly kind: "hook_state"; readonly channelsOpenedAtMs: number | null }
  | { readonly kind: "channel_open_failed"; readonly label: string; readonly error: string }
  /** A caption line from a reader. A channel line also proves the channels stream. */
  | { readonly kind: "caption_read"; readonly origin: ReadSource; readonly atMs: number }
  | {
      readonly kind: "parse_gap";
      readonly atMs: number;
      readonly channel: string;
      readonly parseFailures: number;
      readonly detail: string;
      readonly isInCall: boolean;
    }
  | {
      readonly kind: "tick";
      readonly atMs: number;
      /** The worker's word: this call records now, not stopped or refused. */
      readonly isCapturing: boolean;
      readonly isCaptionsOn: boolean;
      readonly isCaptionsUnavailable: boolean;
      readonly isMenuControl: boolean;
    }
  | { readonly kind: "captions_requested"; readonly atMs: number }
  | { readonly kind: "channels_reopen_requested" }
  | { readonly kind: "notice_dismissed" }
  /** The host declined the call or could not judge it, so the tab sends nothing more for it. */
  | { readonly kind: "capture_refused" };

type Channels =
  | { readonly kind: "closed" }
  | { readonly kind: "open"; readonly openedAtMs: number };
/** Presses on the current caption channels. Once the page asks the user, pressing ends for the
 * call: a press of the policy could stop the stream the user's own press started. */
export type Presses =
  | { readonly kind: "none" }
  | { readonly kind: "pressed"; readonly count: number; readonly lastAtMs: number }
  | { readonly kind: "handed_over"; readonly count: number };
type ChannelCaption =
  | { readonly kind: "never" }
  | { readonly kind: "seen"; readonly lastAtMs: number };
/** What Meet's captions control answered in this call: read on, or read "unavailable". */
type ControlAnswer = "none" | "on" | "unavailable";

export interface CaptionSourceState {
  readonly source: CaptionSource;
  readonly parseFailures: number;
  readonly detail: string | null;
  /** Caption frames arrive but fail to decode, and no caption decoded since. */
  readonly frames: "decoding" | "failing";
  readonly pageStartedMs: number;
  readonly channels: Channels;
  readonly channelCaption: ChannelCaption;
  /** Whether either reader read a caption line in this call. */
  readonly captionHeard: "never" | "heard";
  readonly presses: Presses;
  readonly channelReopens: number;
  readonly controlAnswer: ControlAnswer;
  readonly notice: CaptionNotice;
}

export interface CaptionDecision {
  readonly reportsHealth: boolean;
  readonly isCaptionsRequestDue: boolean;
  readonly isChannelsReopenDue: boolean;
  readonly notice: NoticeAction;
}

export const initialCaptionSource: CaptionSourceState = {
  source: "none",
  parseFailures: 0,
  detail: null,
  frames: "decoding",
  pageStartedMs: 0,
  channels: { kind: "closed" },
  channelCaption: { kind: "never" },
  captionHeard: "never",
  presses: { kind: "none" },
  channelReopens: 0,
  controlAnswer: "none",
  notice: noNotice,
};

interface Step {
  readonly state: CaptionSourceState;
  readonly reportsHealth: boolean;
}

function switchSource(
  state: CaptionSourceState,
  source: CaptionSource,
  detail: string | null,
): Step {
  if (state.source === source) return { state, reportsHealth: false };
  return { state: { ...state, source, detail }, reportsHealth: true };
}

function onCaptionRead(
  state: CaptionSourceState,
  fact: Extract<CaptionFact, { kind: "caption_read" }>,
): Step {
  if (fact.origin === "dom") {
    return { state: { ...state, captionHeard: "heard" }, reportsHealth: false };
  }
  const wasFailing = state.frames === "failing";
  const next: CaptionSourceState = {
    ...state,
    channelCaption: { kind: "seen", lastAtMs: fact.atMs },
    captionHeard: "heard",
    frames: "decoding",
  };
  const switched = switchSource(next, "channel", null);
  return { state: switched.state, reportsHealth: switched.reportsHealth || wasFailing };
}

function onParseGap(
  state: CaptionSourceState,
  fact: Extract<CaptionFact, { kind: "parse_gap" }>,
): Step {
  const isCaptionChannel = fact.channel === "captions" || fact.channel === "captions_v2";
  const next: CaptionSourceState = {
    ...state,
    parseFailures: fact.parseFailures,
    detail: fact.detail,
    frames: isCaptionChannel ? "failing" : state.frames,
  };
  const isChannelQuiet =
    state.channelCaption.kind === "never" ||
    fact.atMs - state.channelCaption.lastAtMs > CAPTION_WAIT_MS;
  // An already running DOM reader reports the new failure count on the next tick.
  if (fact.isInCall && isCaptionChannel && isChannelQuiet) {
    const switched = switchSource(next, "dom", fact.detail);
    return { state: switched.state, reportsHealth: true };
  }
  return { state: next, reportsHealth: true };
}

export type TickFact = Extract<CaptionFact, { kind: "tick" }>;

// Meet shows the control disabled for a moment while the call loads, so only a later reading is
// its refusal. A refusal ends when Meet enables the control again, as after a reconnect.
function nextControlAnswer(state: CaptionSourceState, fact: TickFact): ControlAnswer {
  if (state.controlAnswer === "on" || fact.isCaptionsOn) return "on";
  if (!fact.isCaptionsUnavailable) return "none";
  return fact.atMs - state.pageStartedMs >= CONTROL_LOAD_MS ? "unavailable" : state.controlAnswer;
}

function onTick(state: CaptionSourceState, fact: TickFact): Step {
  const controlAnswer = nextControlAnswer(state, fact);
  const next = { ...state, controlAnswer };
  const openedAtMs = state.channels.kind === "open" ? state.channels.openedAtMs : 0;
  const waitStartMs = Math.max(state.pageStartedMs, openedAtMs);
  if (state.source !== "none" || fact.atMs - waitStartMs < CAPTION_WAIT_MS) {
    return { state: next, reportsHealth: false };
  }
  return switchSource(
    next,
    "dom",
    state.channels.kind === "open"
      ? "no caption frame within 20 s of opening the caption channels"
      : "page hook did not open the caption channels",
  );
}

function apply(state: CaptionSourceState, fact: CaptionFact): Step {
  switch (fact.kind) {
    case "call_began":
      // The failure count and its detail carry over: they describe the page's frames.
      return {
        state: {
          ...initialCaptionSource,
          pageStartedMs: fact.atMs,
          parseFailures: state.parseFailures,
          detail: state.detail,
        },
        reportsHealth: true,
      };
    case "call_ended":
    case "session_dropped":
      return { state: { ...state, source: "none" }, reportsHealth: false };
    case "hook_state": {
      const channels: Channels =
        fact.channelsOpenedAtMs === null
          ? { kind: "closed" }
          : { kind: "open", openedAtMs: fact.channelsOpenedAtMs };
      return { state: { ...state, channels }, reportsHealth: true };
    }
    case "channel_open_failed":
      return {
        state: { ...state, detail: `opening ${fact.label} failed: ${fact.error}` },
        reportsHealth: true,
      };
    case "caption_read":
      return onCaptionRead(state, fact);
    case "parse_gap":
      return onParseGap(state, fact);
    case "captions_requested": {
      const count = pressCount(state) + 1;
      return {
        state: { ...state, presses: { kind: "pressed", count, lastAtMs: fact.atMs } },
        reportsHealth: false,
      };
    }
    case "channels_reopen_requested":
      return {
        state: { ...state, channelReopens: state.channelReopens + 1, presses: { kind: "none" } },
        reportsHealth: false,
      };
    case "tick":
      return onTick(state, fact);
    case "notice_dismissed":
    case "capture_refused":
      return { state, reportsHealth: false };
  }
}

/** The policy's step: the next state and what the content script should do now. */
export function decide(
  state: CaptionSourceState,
  fact: CaptionFact,
): { readonly state: CaptionSourceState; readonly decision: CaptionDecision } {
  const step = apply(state, fact);
  const notice = stepNotice(state.notice, fact, {
    isPressingSpent: fact.kind === "tick" && isPressingSpent(step.state, fact),
    isCaptionHeard: step.state.captionHeard === "heard",
    isRefused: step.state.controlAnswer === "unavailable",
    isCaptionsAbsent:
      fact.kind === "tick" &&
      step.state.captionHeard === "never" &&
      fact.atMs - step.state.pageStartedMs >= CAPTIONS_ABSENT_MS &&
      !isPressAnswerPending(step.state, fact.atMs),
  });
  // Only the turn-on notice asks the user to press; a refusal ends when Meet enables the control.
  const isAskingUser = notice.notice.kind === "shown" && notice.notice.reason === "turn_on";
  const presses = isAskingUser ? handOver(step.state.presses) : step.state.presses;
  const next = { ...step.state, notice: notice.notice, presses };
  return {
    state: next,
    decision: {
      reportsHealth: step.reportsHealth,
      isCaptionsRequestDue: isCaptionsRequestDue(next, fact),
      isChannelsReopenDue: isChannelsReopenDue(next, fact),
      notice: notice.action,
    },
  };
}
