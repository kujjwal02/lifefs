// The worker's one Meet tab capture as a lifecycle. `stepCapture` is pure; tab-video.ts runs its
// effects and feeds back what Chrome and the offscreen document answered.
import { z } from "zod";
import type { VideoCaptureState } from "../gen/VideoCaptureState";
import type { StopReason } from "./offscreen-messages";

// A target that fails to start this many times in a row waits for an invocation or a new target.
const MAX_START_ATTEMPTS = 2;

const targetSchema = z.object({
  tabId: z.number(),
  sessionId: z.string(),
  /** The code in the tab's address. The native host finds the call folder by it. */
  meetingCode: z.string(),
});
export type CaptureTarget = z.infer<typeof targetSchema>;

export const tabCaptureSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("idle") }),
  z.object({ kind: z.literal("starting"), target: targetSchema, attempt: z.number() }),
  // Chrome gives a tab's stream id only after the user invoked the extension on that tab.
  z.object({ kind: z.literal("needs_click"), target: targetSchema }),
  z.object({ kind: z.literal("recording"), target: targetSchema, captureId: z.string() }),
  z.object({ kind: z.literal("failed"), target: targetSchema, attemptCount: z.number() }),
]);
export type TabCapture = z.infer<typeof tabCaptureSchema>;
export const IDLE: TabCapture = { kind: "idle" };

/** The Meet tab whose call records now, if any. */
export type Wanted =
  | { readonly kind: "none" }
  | { readonly kind: "tab"; readonly target: CaptureTarget };

export type CaptureEvent =
  | { readonly kind: "wanted"; readonly wanted: Wanted }
  | { readonly kind: "grant_missing" }
  | { readonly kind: "started"; readonly captureId: string }
  | { readonly kind: "start_failed"; readonly detail: string }
  | { readonly kind: "invoked"; readonly tabId: number }
  /** The offscreen document ended the capture by itself: the tab's track ended. */
  | { readonly kind: "capture_stopped"; readonly captureId: string; readonly detail: string }
  | { readonly kind: "capture_failed"; readonly captureId: string; readonly detail: string }
  /** The offscreen document no longer runs the stored capture. */
  | { readonly kind: "capture_lost" }
  | { readonly kind: "tab_gone"; readonly tabId: number };

export type CaptureEffect =
  | { readonly kind: "start"; readonly target: CaptureTarget }
  | { readonly kind: "stop"; readonly reason: StopReason }
  | {
      readonly kind: "tell_app";
      readonly sessionId: string;
      readonly state: VideoCaptureState;
      readonly detail: string | null;
    };

export interface CaptureStep {
  readonly state: TabCapture;
  readonly effects: readonly CaptureEffect[];
}

const stay = (state: TabCapture): CaptureStep => ({ state, effects: [] });

function begin(target: CaptureTarget, attempt: number, before: readonly CaptureEffect[] = []) {
  const state: TabCapture = { kind: "starting", target, attempt };
  return { state, effects: [...before, { kind: "start", target } as const] };
}

function isSameTarget(wanted: Wanted, target: CaptureTarget): boolean {
  return (
    wanted.kind === "tab" &&
    wanted.target.tabId === target.tabId &&
    wanted.target.sessionId === target.sessionId
  );
}

function told(target: CaptureTarget, state: VideoCaptureState, detail: string | null) {
  return { kind: "tell_app", sessionId: target.sessionId, state, detail } as const;
}

function turnTo(wanted: Wanted, before: readonly CaptureEffect[] = []): CaptureStep {
  return wanted.kind === "tab" ? begin(wanted.target, 1, before) : { state: IDLE, effects: before };
}

function onWanted(state: TabCapture, wanted: Wanted): CaptureStep {
  switch (state.kind) {
    case "idle":
      return turnTo(wanted);
    case "starting":
      return stay(state);
    // The host holds a click request while the capture waits, so leaving the wait tells it.
    case "needs_click":
      if (isSameTarget(wanted, state.target)) return stay(state);
      return turnTo(wanted, [told(state.target, "stopped", "not_wanted")]);
    case "failed":
      if (!isSameTarget(wanted, state.target)) return turnTo(wanted);
      return state.attemptCount < MAX_START_ATTEMPTS
        ? begin(state.target, state.attemptCount + 1)
        : stay(state);
    case "recording":
      if (isSameTarget(wanted, state.target)) return stay(state);
      return turnTo(wanted, [
        { kind: "stop", reason: "not_wanted" },
        told(state.target, "stopped", "not_wanted"),
      ]);
  }
}

function onInvoked(state: TabCapture, tabId: number): CaptureStep {
  switch (state.kind) {
    case "needs_click":
    case "failed":
      return state.target.tabId === tabId ? begin(state.target, 1) : stay(state);
    case "idle":
    case "starting":
    case "recording":
      return stay(state);
  }
}

function onTabGone(state: TabCapture, tabId: number): CaptureStep {
  switch (state.kind) {
    case "idle":
      return stay(state);
    case "starting":
    case "failed":
      return state.target.tabId === tabId ? { state: IDLE, effects: [] } : stay(state);
    case "needs_click":
      if (state.target.tabId !== tabId) return stay(state);
      return { state: IDLE, effects: [told(state.target, "stopped", "tab_gone")] };
    case "recording":
      if (state.target.tabId !== tabId) return stay(state);
      return {
        state: IDLE,
        effects: [{ kind: "stop", reason: "tab_gone" }, told(state.target, "stopped", "tab_gone")],
      };
  }
}

export function stepCapture(state: TabCapture, event: CaptureEvent): CaptureStep {
  switch (event.kind) {
    case "wanted":
      return onWanted(state, event.wanted);
    case "invoked":
      return onInvoked(state, event.tabId);
    case "tab_gone":
      return onTabGone(state, event.tabId);
    case "grant_missing":
      if (state.kind !== "starting") return stay(state);
      return {
        state: { kind: "needs_click", target: state.target },
        effects: [told(state.target, "needs_click", null)],
      };
    case "started":
      if (state.kind !== "starting") return stay(state);
      return stay({ kind: "recording", target: state.target, captureId: event.captureId });
    case "start_failed":
      if (state.kind !== "starting") return stay(state);
      return {
        state: { kind: "failed", target: state.target, attemptCount: state.attempt },
        effects: [told(state.target, "failed", event.detail)],
      };
    case "capture_stopped":
      if (state.kind !== "recording" || state.captureId !== event.captureId) return stay(state);
      return { state: IDLE, effects: [told(state.target, "stopped", event.detail)] };
    case "capture_failed":
      if (state.kind !== "recording" || state.captureId !== event.captureId) return stay(state);
      return {
        state: { kind: "failed", target: state.target, attemptCount: 1 },
        effects: [told(state.target, "failed", event.detail)],
      };
    case "capture_lost":
      if (state.kind !== "recording") return stay(state);
      return { state: IDLE, effects: [told(state.target, "stopped", "capture_lost")] };
  }
}
