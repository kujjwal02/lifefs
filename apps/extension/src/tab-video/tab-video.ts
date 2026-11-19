// Meet tab video: the worker side. It picks the Meet tab whose session captures, opens the
// offscreen document that records it, and forwards the document's fragments and states to the
// native host, which writes them into the call folder. It owns one capture at a time.
//
// Chrome hands out a tab's stream id only after an invocation of the extension on that tab (the
// popup or the context menu entry). Until then the capture sits in `needs_click`.
//
// chrome.storage.session key `video_capture` holds the lifecycle (capture-rules.ts `TabCapture`).
import { MEET_ORIGIN, MEET_TABS } from "../shared/names";
import { readBook, readSessionValue } from "../worker/worker-storage";
import { createAppForwarder, type TabVideoHost } from "./app-forward";
import {
  type CaptureEffect,
  type CaptureEvent,
  IDLE,
  stepCapture,
  type TabCapture,
  tabCaptureSchema,
  type CaptureTarget,
} from "./capture-rules";
import {
  closeOffscreen,
  offscreenStatus,
  startOffscreen,
  stopOffscreen,
} from "./offscreen-link";
import {
  OFFSCREEN_PATH,
  type OffscreenFragment,
  type OffscreenToWorker,
  offscreenToWorkerSchema,
} from "./offscreen-messages";
import { capturingSignature, wantedTab } from "./wanted-tab";

export const VIDEO_CAPTURE_KEY = "video_capture";
// worker-storage.ts keeps the session book under this chrome.storage.local key.
const SESSION_BOOK_KEY = "sessions";
const MENU_ID = "lifefs-meet-record-tab";

export interface TabVideo {
  readonly reconcile: () => void;
  /** The user invoked the extension on the tab, which grants its stream id for the tab's life. */
  readonly onInvoked: (tabId: number) => void;
  /** The popup opened, which is an invocation on the active tab. */
  readonly onPopupOpened: () => void;
  readonly onAppWelcomed: () => void;
}

export function createTabVideo(host: TabVideoHost): TabVideo {
  const { forwardToApp, flushBuffered } = createAppForwarder(host);
  // By session id, so a fragment goes on at once, ahead of the state that ends its capture.
  const meetingCodes = new Map<string, string>();
  // The capturing sessions at the last reconcile. The book changes with every caption, and only
  // a change of this needs the offscreen document asked.
  let lastSignature = "unread";
  let chain: Promise<unknown> = Promise.resolve();

  function serially(task: () => Promise<void>): void {
    chain = chain.then(task).catch((error: unknown) => {
      console.error("lifefs-meet video:", error);
    });
  }

  async function readCapture(): Promise<TabCapture> {
    return (await readSessionValue(VIDEO_CAPTURE_KEY, tabCaptureSchema)) ?? IDLE;
  }

  async function start(target: CaptureTarget): Promise<CaptureEvent> {
    meetingCodes.set(target.sessionId, target.meetingCode);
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
    const reply = await startOffscreen(streamId, target.sessionId, captureId);
    switch (reply.kind) {
      case "started":
        return { kind: "started", captureId };
      case "refused":
        await closeOffscreen();
        return { kind: "start_failed", detail: reply.error };
    }
  }

  // Runs one effect. A start answers with the event that tells how it went.
  async function run(effect: CaptureEffect): Promise<CaptureEvent | undefined> {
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
        forwardToApp({
          type: "video_state",
          session_id: effect.sessionId,
          state: effect.state,
          detail: effect.detail,
        });
        return undefined;
    }
  }

  async function dispatch(event: CaptureEvent): Promise<void> {
    const step = stepCapture(await readCapture(), event);
    await chrome.storage.session.set({ [VIDEO_CAPTURE_KEY]: step.state });
    for (const effect of step.effects) {
      const answer = await run(effect);
      if (answer !== undefined) await dispatch(answer);
    }
  }

  // A restarted worker or a closed document can leave the stored capture or the document stale.
  async function settleStale(): Promise<void> {
    const stored = await readCapture();
    const live = await offscreenStatus();
    switch (stored.kind) {
      case "recording":
        if (live.kind === "capturing" && live.capture_id === stored.captureId) return;
        await stopOffscreen("not_wanted");
        await closeOffscreen();
        await dispatch({ kind: "capture_lost" });
        return;
      case "starting":
        // No start is in flight here: starts run on this chain. The worker stopped during one.
        await stopOffscreen("not_wanted");
        await closeOffscreen();
        await dispatch({ kind: "start_failed", detail: "worker_restarted" });
        return;
      case "idle":
      case "needs_click":
      case "failed":
        if (live.kind === "capturing") await stopOffscreen("not_wanted");
        await closeOffscreen();
        return;
    }
  }

  async function reconcileNow(): Promise<void> {
    await settleStale();
    await dispatch({ kind: "wanted", wanted: await wantedTab(await readBook()) });
  }

  function reconcile(): void {
    serially(reconcileNow);
  }

  function onInvoked(tabId: number): void {
    serially(async () => {
      await dispatch({ kind: "invoked", tabId });
      await reconcileNow();
    });
  }

  function onPopupOpened(): void {
    void chrome.tabs.query({ active: true, lastFocusedWindow: true }).then(([tab]) => {
      if (tab?.id !== undefined) onInvoked(tab.id);
    });
  }

  function onTabGone(tabId: number): void {
    serially(() => dispatch({ kind: "tab_gone", tabId }));
  }

  function takeOffscreenMessage(raw: unknown, sender: chrome.runtime.MessageSender): void {
    if (sender.id !== chrome.runtime.id || sender.url !== chrome.runtime.getURL(OFFSCREEN_PATH)) {
      return;
    }
    const parsed = offscreenToWorkerSchema.safeParse(raw);
    if (!parsed.success) return;
    const message = parsed.data;
    switch (message.type) {
      case "video_fragment":
        onFragment(message.fragment);
        return;
      case "capture_state":
        onCaptureState(message);
        return;
    }
  }

  function onFragment(fragment: OffscreenFragment): void {
    const meetingCode = meetingCodes.get(fragment.session_id);
    if (meetingCode !== undefined) {
      forwardToApp({ type: "video_fragment", ...fragment, meeting_code: meetingCode });
      return;
    }
    // A restarted worker lost the map; the stored capture names the code.
    serially(async () => {
      const stored = await readCapture();
      if (stored.kind !== "recording" || stored.target.sessionId !== fragment.session_id) return;
      meetingCodes.set(fragment.session_id, stored.target.meetingCode);
      forwardToApp({
        type: "video_fragment",
        ...fragment,
        meeting_code: stored.target.meetingCode,
      });
    });
  }

  function onCaptureState(message: Extract<OffscreenToWorker, { type: "capture_state" }>): void {
    const { capture_id: captureId, session_id: sessionId } = message;
    const detail = message.detail ?? "";
    switch (message.state) {
      case "capturing":
        forwardToApp({
          type: "video_state",
          session_id: sessionId,
          state: "capturing",
          detail: null,
        });
        return;
      case "stopped":
      case "failed": {
        const kind = message.state === "stopped" ? "capture_stopped" : "capture_failed";
        serially(async () => {
          await dispatch({ kind, captureId, detail });
          // The tab's grant may still hold, so one more start can pick the call back up.
          await reconcileNow();
        });
        return;
      }
    }
  }

  chrome.runtime.onMessage.addListener((raw: unknown, sender) => {
    takeOffscreenMessage(raw, sender);
    return undefined;
  });

  chrome.runtime.onInstalled.addListener(() => {
    chrome.contextMenus.removeAll(() => {
      chrome.contextMenus.create(
        {
          id: MENU_ID,
          title: "Record this tab's video",
          contexts: ["action", "page"],
          documentUrlPatterns: [MEET_TABS],
        },
        () => void chrome.runtime.lastError,
      );
    });
  });

  chrome.contextMenus.onClicked.addListener((clicked, tab) => {
    if (clicked.menuItemId === MENU_ID && tab?.id !== undefined) onInvoked(tab.id);
  });

  chrome.tabs.onRemoved.addListener(onTabGone);

  // Without the tabs permission, tab.url is unset once the tab leaves meet.google.com.
  chrome.tabs.onUpdated.addListener((tabId, change, tab) => {
    if (change.url === undefined && change.status !== "loading") return;
    if (tab.url?.startsWith(MEET_ORIGIN) !== true) onTabGone(tabId);
  });

  // Every change of a session's recording state lands in the stored book.
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local" || !(SESSION_BOOK_KEY in changes)) return;
    serially(async () => {
      const signature = capturingSignature(await readBook());
      if (signature === lastSignature) return;
      lastSignature = signature;
      await reconcileNow();
    });
  });

  function onAppWelcomed(): void {
    flushBuffered();
  }

  return { reconcile, onInvoked, onPopupOpened, onAppWelcomed };
}
