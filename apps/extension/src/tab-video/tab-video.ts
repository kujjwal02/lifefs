// Meet tab video: the worker side. It picks the Meet tab whose session captures, opens the
// offscreen document that records it, and forwards the document's fragments and states to the
// native host, which writes them into the call folder. It owns one capture at a time.
//
// Chrome hands out a tab's stream id only after an invocation of the extension on that tab (the
// popup or the context menu entry). Until then the capture sits in `needs_click`.
//
// chrome.storage.session key `video_capture` holds the lifecycle (capture-rules.ts `TabCapture`).
import { MEET_ORIGIN, MEET_TABS } from "../shared/names";
import { readBook } from "../worker/worker-storage";
import { createAppForwarder, type TabVideoHost } from "./app-forward";
import {
  type CaptureDriver,
  createCaptureDriver,
  dispatch,
  readCapture,
  reconcileNow,
} from "./capture-driver";
import {
  OFFSCREEN_PATH,
  type OffscreenFragment,
  type OffscreenToWorker,
  offscreenToWorkerSchema,
} from "./offscreen-messages";
import { capturingSignature } from "./wanted-tab";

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

function onFragment(driver: CaptureDriver, fragment: OffscreenFragment): void {
  const meetingCode = driver.meetingCodes.get(fragment.session_id);
  if (meetingCode !== undefined) {
    driver.forwardToApp({ type: "video_fragment", ...fragment, meeting_code: meetingCode });
    return;
  }
  // A restarted worker lost the map; the stored capture names the code.
  driver.serially(async () => {
    const stored = await readCapture();
    if (stored.kind !== "recording" || stored.target.sessionId !== fragment.session_id) return;
    driver.meetingCodes.set(fragment.session_id, stored.target.meetingCode);
    driver.forwardToApp({
      type: "video_fragment",
      ...fragment,
      meeting_code: stored.target.meetingCode,
    });
  });
}

function onCaptureState(
  driver: CaptureDriver,
  message: Extract<OffscreenToWorker, { type: "capture_state" }>,
): void {
  const { capture_id: captureId, session_id: sessionId } = message;
  const detail = message.detail ?? "";
  switch (message.state) {
    case "capturing":
      driver.forwardToApp({
        type: "video_state",
        session_id: sessionId,
        state: "capturing",
        detail: null,
      });
      return;
    case "stopped":
    case "failed": {
      const kind = message.state === "stopped" ? "capture_stopped" : "capture_failed";
      driver.serially(async () => {
        await dispatch(driver, { kind, captureId, detail });
        // The tab's grant may still hold, so one more start can pick the call back up.
        await reconcileNow(driver);
      });
      return;
    }
  }
}

function takeOffscreenMessage(
  driver: CaptureDriver,
  raw: unknown,
  sender: chrome.runtime.MessageSender,
): void {
  if (sender.id !== chrome.runtime.id || sender.url !== chrome.runtime.getURL(OFFSCREEN_PATH)) {
    return;
  }
  const parsed = offscreenToWorkerSchema.safeParse(raw);
  if (!parsed.success) return;
  const message = parsed.data;
  switch (message.type) {
    case "video_fragment":
      onFragment(driver, message.fragment);
      return;
    case "capture_state":
      onCaptureState(driver, message);
      return;
  }
}

function addRecordMenu(onInvoked: (tabId: number) => void): void {
  chrome.runtime.onInstalled.addListener(() => {
    chrome.contextMenus.removeAll(() => {
      chrome.contextMenus.create(
        {
          id: MENU_ID,
          title: "Record this tab's video",
          contexts: ["action", "page"],
          documentUrlPatterns: [MEET_TABS],
        },
        () => {
          // Reading lastError marks it handled, so Chrome does not report it as unchecked.
          const createError = chrome.runtime.lastError;
          if (createError !== undefined) {
            console.warn("lifefs-meet video: context menu not created:", createError.message);
          }
        },
      );
    });
  });
  chrome.contextMenus.onClicked.addListener((clicked, tab) => {
    if (clicked.menuItemId === MENU_ID && tab?.id !== undefined) onInvoked(tab.id);
  });
}

function watchTabs(driver: CaptureDriver): void {
  const onTabGone = (tabId: number) => {
    driver.serially(() => dispatch(driver, { kind: "tab_gone", tabId }));
  };
  chrome.tabs.onRemoved.addListener(onTabGone);
  // Without the tabs permission, tab.url is unset once the tab leaves meet.google.com.
  chrome.tabs.onUpdated.addListener((tabId, change, tab) => {
    if (change.url === undefined && change.status !== "loading") return;
    if (tab.url?.startsWith(MEET_ORIGIN) !== true) onTabGone(tabId);
  });
}

// Every change of a session's recording state lands in the stored book.
function watchSessionBook(driver: CaptureDriver): void {
  // The capturing sessions at the last reconcile. The book changes with every caption, and only
  // a change of this needs the offscreen document asked.
  let lastSignature = "unread";
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local" || !(SESSION_BOOK_KEY in changes)) return;
    driver.serially(async () => {
      const signature = capturingSignature(await readBook());
      if (signature === lastSignature) return;
      lastSignature = signature;
      await reconcileNow(driver);
    });
  });
}

export function createTabVideo(host: TabVideoHost): TabVideo {
  const { forwardToApp, flushBuffered } = createAppForwarder(host);
  const driver = createCaptureDriver(forwardToApp);

  function reconcile(): void {
    driver.serially(() => reconcileNow(driver));
  }

  function onInvoked(tabId: number): void {
    driver.serially(async () => {
      await dispatch(driver, { kind: "invoked", tabId });
      await reconcileNow(driver);
    });
  }

  function onPopupOpened(): void {
    void chrome.tabs.query({ active: true, lastFocusedWindow: true }).then(([tab]) => {
      if (tab?.id !== undefined) onInvoked(tab.id);
    });
  }

  chrome.runtime.onMessage.addListener((raw: unknown, sender) => {
    takeOffscreenMessage(driver, raw, sender);
    return undefined;
  });
  addRecordMenu(onInvoked);
  watchTabs(driver);
  watchSessionBook(driver);

  function onAppWelcomed(): void {
    flushBuffered();
  }

  return { reconcile, onInvoked, onPopupOpened, onAppWelcomed };
}
