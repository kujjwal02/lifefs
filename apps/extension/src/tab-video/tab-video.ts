// Meet tab video: the worker side. It picks the Meet tab whose session captures, opens the
// offscreen document that records it, and forwards the document's fragments and states to the
// native host, which writes them into the call folder. It owns one capture at a time.
//
// Chrome hands out a tab's stream id only after an invocation of the extension on that tab (the
// popup, the context menu entry or the shortcut). Until then the capture sits in `needs_click`,
// and a notification asks for the click.
//
// chrome.storage.session key `video_capture` holds the lifecycle (capture-rules.ts `TabCapture`).
import { MEET_ORIGIN, MEET_TABS } from "../shared/names";
import { createAppForwarder, type TabVideoHost } from "./app-forward";
import {
  type CaptureDriver,
  createCaptureDriver,
  dispatch,
  needsClickTabId,
  reconcileNow,
} from "./capture-driver";
import {
  OFFSCREEN_PATH,
  type OffscreenFragment,
  type OffscreenToWorker,
  offscreenToWorkerSchema,
} from "./offscreen-messages";
import { ARM_TAB_VIDEO_COMMAND, RECORD_TAB_COMMAND } from "./click-notice";
import { planShortcut } from "./shortcut-plan";
import { capturingSignature } from "./wanted-tab";

const MENU_ID = "lifefs-meet-record-tab";

export interface TabVideo {
  readonly reconcile: () => void;
  /** The user invoked the extension on the tab, which grants its stream id for the tab's life. */
  readonly onInvoked: (tabId: number) => void;
  /** The popup opened, which is an invocation on the active tab. */
  readonly onPopupOpened: () => void;
  readonly onAppWelcomed: () => void;
  /** The worker stored its session book, so the capturing sessions may have changed. */
  readonly onBookChanged: () => void;
}

// At once, off the capture chain: the state that ends this capture runs on the chain, so the
// fragment reaches the host ahead of it.
function onFragment(driver: CaptureDriver, fragment: OffscreenFragment): void {
  driver.forwardToApp({ type: "video_fragment", ...fragment });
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

// A fragment arrives every 2 s and wakes the worker, so the 10 s silence of the app is checked
// on it. The reconcile then finds no wanted session and stops the capture.
function stopIfAppSilent(driver: CaptureDriver, host: TabVideoHost): void {
  void host.isAppSilent().then((isSilent) => {
    if (!isSilent) return;
    driver.serially(() => reconcileNow(driver));
  });
}

function takeOffscreenMessage(
  driver: CaptureDriver,
  host: TabVideoHost,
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
      stopIfAppSilent(driver, host);
      return;
    case "capture_state":
      onCaptureState(driver, message);
      return;
  }
}

function addRecordInvocations(
  onInvoked: (tabId: number) => void,
  onShortcut: (tabId: number) => void,
  onArmPress: (tabId: number) => void,
): void {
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
  chrome.commands.onCommand.addListener((command, tab) => {
    if (tab?.id === undefined) return;
    if (command === RECORD_TAB_COMMAND) onShortcut(tab.id);
    else if (command === ARM_TAB_VIDEO_COMMAND) onArmPress(tab.id);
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

function runShortcut(driver: CaptureDriver, host: TabVideoHost, tabId: number): void {
  driver.serially(async () => {
    const plan = planShortcut({
      isPressExpected: (await needsClickTabId()) !== undefined,
      pressedTab: await host.pressedTab(tabId),
    });
    switch (plan.kind) {
      case "arm_video":
        await dispatch(driver, { kind: "invoked", tabId });
        await reconcileNow(driver);
        return;
      case "stop_tab":
      case "resume_tab":
      case "stop_every_call":
        host.applyShortcut(plan, tabId);
        return;
    }
  });
}

export function createTabVideo(host: TabVideoHost): TabVideo {
  const { forwardToApp, flushBuffered } = createAppForwarder(host);
  const driver = createCaptureDriver(forwardToApp, host.capturingSessions);
  // The capturing sessions at the last reconcile. The book changes with every caption, and only
  // a change of this needs the offscreen document asked.
  let lastSignature = "unread";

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
    takeOffscreenMessage(driver, host, raw, sender);
    return undefined;
  });

  // The desktop's press (decision 91). It arms only while a capture waits, so a press for a
  // request the user already answered, or one that lands after the capture started, does nothing.
  function onArmPress(tabId: number): void {
    driver.serially(async () => {
      if ((await needsClickTabId()) === undefined) return;
      await dispatch(driver, { kind: "invoked", tabId });
      await reconcileNow(driver);
    });
  }

  addRecordInvocations(
    onInvoked,
    (tabId) => {
      runShortcut(driver, host, tabId);
    },
    onArmPress,
  );
  watchTabs(driver);

  function onAppWelcomed(): void {
    flushBuffered();
  }

  function onBookChanged(): void {
    driver.serially(async () => {
      const signature = capturingSignature(await driver.capturingSessions());
      if (signature === lastSignature) return;
      lastSignature = signature;
      await reconcileNow(driver);
    });
  }

  return { reconcile, onInvoked, onPopupOpened, onAppWelcomed, onBookChanged };
}
