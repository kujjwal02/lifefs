// Runs the capture lifecycle (capture-rules.ts) against Chrome: stores each state, carries out its
// effects on the offscreen document, and feeds the answers back in. Every task runs on one chain,
// so two steps never interleave.
import { readSessionValue, VIDEO_CAPTURE_KEY } from "../shared/worker-state";
import type { TabVideoHost, VideoMessage } from "./app-forward";
import {
  type CaptureEffect,
  type CaptureEvent,
  type CaptureTarget,
  IDLE,
  stepCapture,
  type TabCapture,
  tabCaptureSchema,
} from "./capture-rules";
import { followClickNotice } from "./click-notice";
import { closeOffscreen, offscreenStatus, startOffscreen, stopOffscreen } from "./offscreen-link";
import { wantedTab } from "./wanted-tab";

/** The chrome.storage.session key of the capture state. The toolbar follows its changes. */
export { VIDEO_CAPTURE_KEY };

/** What every capture step shares. */
export interface CaptureDriver {
  readonly forwardToApp: (message: VideoMessage) => void;
  readonly capturingSessions: TabVideoHost["capturingSessions"];
  /** Queues a task behind every earlier one. A failed task is logged and the chain goes on. */
  readonly serially: (task: () => Promise<void>) => void;
}

export function createCaptureDriver(
  forwardToApp: (message: VideoMessage) => void,
  capturingSessions: TabVideoHost["capturingSessions"],
): CaptureDriver {
  let chain: Promise<unknown> = Promise.resolve();
  return {
    forwardToApp,
    capturingSessions,
    serially(task) {
      chain = chain.then(task).catch((error: unknown) => {
        console.error("lifefs-meet video:", error);
      });
    },
  };
}

async function readCapture(): Promise<TabCapture> {
  return (await readSessionValue(VIDEO_CAPTURE_KEY, tabCaptureSchema)) ?? IDLE;
}

/** The tab whose video waits for the user to click the extension, if one does. */
export async function needsClickTabId(): Promise<number | undefined> {
  const capture = await readCapture();
  return capture.kind === "needs_click" ? capture.target.tabId : undefined;
}

/** The tab whose video records now, if one does. */
export async function recordingTabId(): Promise<number | undefined> {
  const capture = await readCapture();
  return capture.kind === "recording" ? capture.target.tabId : undefined;
}

async function start(target: CaptureTarget): Promise<CaptureEvent> {
  let streamId: string;
  try {
    streamId = await chrome.tabCapture.getMediaStreamId({ targetTabId: target.tabId });
  } catch (error) {
    const text = error instanceof Error ? error.message : String(error);
    // Without a grant Chrome says "Extension has not been invoked for the current page".
    return text.includes("invoked")
      ? { kind: "grant_missing" }
      : { kind: "start_failed", detail: text };
  }
  const captureId = Array.from(crypto.getRandomValues(new Uint8Array(8)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  const reply = await startOffscreen(streamId, target, captureId);
  switch (reply.kind) {
    case "started":
      return { kind: "started", captureId };
    case "refused":
      await closeOffscreen();
      return { kind: "start_failed", detail: reply.error };
  }
}

// Runs one effect. A start answers with the event that tells how it went.
async function run(
  driver: CaptureDriver,
  effect: CaptureEffect,
): Promise<CaptureEvent | undefined> {
  switch (effect.kind) {
    case "start":
      return start(effect.target);
    case "stop":
      // The document sends the last fragment before it answers, so the host gets it ahead of
      // the `stopped` state that follows.
      await stopOffscreen(effect.reason);
      await closeOffscreen();
      return undefined;
    case "tell_app":
      driver.forwardToApp({
        type: "video_state",
        session_id: effect.sessionId,
        state: effect.state,
        detail: effect.detail,
      });
      return undefined;
  }
}

export async function dispatch(driver: CaptureDriver, event: CaptureEvent): Promise<void> {
  const before = await readCapture();
  const step = stepCapture(before, event);
  await chrome.storage.session.set({ [VIDEO_CAPTURE_KEY]: step.state });
  await followClickNotice(before, step.state);
  for (const effect of step.effects) {
    const answer = await run(driver, effect);
    if (answer !== undefined) await dispatch(driver, answer);
  }
}

// A restarted worker or a closed document can leave the stored capture or the document stale.
async function settleStale(driver: CaptureDriver): Promise<void> {
  const stored = await readCapture();
  const live = await offscreenStatus();
  switch (stored.kind) {
    case "recording":
      if (live.kind === "capturing" && live.capture_id === stored.captureId) return;
      await stopOffscreen("not_wanted");
      await closeOffscreen();
      await dispatch(driver, { kind: "capture_lost" });
      return;
    case "starting":
      // No start is in flight here: starts run on this chain. The worker stopped during one.
      await stopOffscreen("not_wanted");
      await closeOffscreen();
      await dispatch(driver, { kind: "start_failed", detail: "worker_restarted" });
      return;
    case "idle":
    case "needs_click":
    case "failed":
      if (live.kind === "capturing") await stopOffscreen("not_wanted");
      await closeOffscreen();
      return;
  }
}

export async function reconcileNow(driver: CaptureDriver): Promise<void> {
  await settleStale(driver);
  await dispatch(driver, {
    kind: "wanted",
    wanted: await wantedTab(await driver.capturingSessions()),
  });
}
