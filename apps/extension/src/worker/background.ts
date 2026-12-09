// Service worker. It keeps each call event in chrome.storage.local until the desktop app acks
// it, and holds the native messaging port to the app. session-rules.ts decides what each tab
// message, tab change, alarm and popup press does; the modules here run storage and effects.
// Chrome registers listeners only from the worker's first run, so they all register at load.
import { MEET_ORIGIN, MEET_TABS, POPUP_PORT_NAME, TAB_PORT_NAME } from "../shared/names";
import { tabToWorkerSchema } from "../shared/tab-messages";
import { VIDEO_CAPTURE_KEY } from "../tab-video/capture-driver";
import { settleClickNotice } from "../tab-video/click-notice";
import { createTabVideo } from "../tab-video/tab-video";
import { CALL_STATUS_KEY, DEBUG_MODE_KEY, popupToWorkerSchema } from "../shared/worker-state";
import { closeIfIdle, onAppMessage, reloadForMismatch } from "./app-messages";
import { isAppSilent, readCallStatus, videoWantedSessionIds } from "./call-status";
import { NativeConnection } from "./native-port";
import {
  capturingSessions,
  isCapturing,
  type Session,
  sessionOfTab,
} from "./session-book";
import { type SessionInput } from "./session-rules";
import { apply, PENDING_END_ALARM } from "./session-runner";
import { forgetCaptionLook, noteCaptionLook } from "./caption-looks";
import { relayTelemetry, tellDebugMode } from "./telemetry-relay";
import { hasWork, refreshLooks, serially, TabPorts, type WorkerContext } from "./worker-context";
import { BOOK_KEY, readBook } from "./worker-storage";

const RECONNECT_ALARM = "lifefs-meet-reconnect";
// The desktop calls the extension stale after 35 minutes without a hello or an open port, so a
// check-in every 15 minutes leaves room for one late alarm.
const CHECK_IN_ALARM = "lifefs-meet-check-in";
const CHECK_IN_EVERY_MINUTES = 15;
// The isolated-world content script, as scripts/build.ts names it.
const CONTENT_SCRIPT_FILE = "content.js";

const popups = new Set<chrome.runtime.Port>();
const tabs = new TabPorts();
const native: NativeConnection = new NativeConnection({
  openSessionIds: async () => {
    const book = await readBook();
    return Object.entries(book.sessions).flatMap(([id, s]) => (s.phase === "ended" ? [] : [id]));
  },
  hasWork: () => hasWork(popups),
  onMessage: (message) => {
    onAppMessage(context, message);
    if (message.type === "welcome") tabVideo.onAppWelcomed();
  },
  onProtocolMismatch: reloadForMismatch,
  onLinkChanged: () => {
    serially(refreshLooks);
  },
});
const context: WorkerContext = { tabs, popups, native };
// Records the Meet tab of a session that captures; it follows the stored session book.
const tabVideo = createTabVideo({
  sendToApp: (message) => native.send(message),
  ensureApp: () => void native.ensure(),
  // The app decides whose video it wants, and wants none once it has been silent for 10 s.
  capturingSessions: async () => {
    const wanted = await videoWantedSessionIds(Date.now());
    return capturingSessions(await readBook()).filter(({ sessionId }) => wanted.has(sessionId));
  },
  isAppSilent: async () => isAppSilent(await readCallStatus(), Date.now()),
  pressedTab: async (tabId) => {
    const book = await readBook();
    const held = sessionOfTab(book, tabId);
    if (held === undefined) {
      const liveCallCount = Object.values(book.sessions).filter(
        (session) =>
          session.phase !== "ended" &&
          (session.recording.kind === "capturing" || session.recording.kind === "resuming"),
      ).length;
      return { kind: "no_call", liveCallCount };
    }
    switch (held[1].recording.kind) {
      case "capturing":
      case "resuming":
        return { kind: "records" };
      case "stopped":
        return { kind: "stopped" };
      case "declined":
      case "unjudged":
        return { kind: "not_recorded" };
    }
  },
  applyShortcut: (plan, tabId) => {
    const pressedAtMs = Date.now();
    serially(async () => {
      switch (plan.kind) {
        case "stop_tab":
          await apply(context, { kind: "stop", tabId, pressedAtMs });
          return;
        case "resume_tab":
          await apply(context, { kind: "resume_recording", tabId });
          return;
        case "stop_every_call":
          await apply(context, { kind: "stop_every" });
          return;
      }
    });
  },
});

function connectTab(port: chrome.runtime.Port): void {
  const tabId = port.sender?.tab?.id;
  if (tabId === undefined) return;
  tabs.set(tabId, port);
  void tellDebugMode(port);
  port.onMessage.addListener((raw: unknown) => {
    const parsed = tabToWorkerSchema.safeParse(raw);
    if (!parsed.success) return;
    const message = parsed.data;
    switch (message.type) {
      // Debug material: raw page frames can hold content, so they go only for a session that
      // captures, and only when the app listens.
      case "frame_failed":
      case "page_snapshot":
        serially(async () => {
          if (isCapturing(await readBook(), message.session_id)) native.send(message);
        });
        return;
      // On the chain, so telemetry never overtakes the call_started it belongs to.
      case "telemetry":
        serially(() => relayTelemetry(context, message));
        return;
      case "caption_look":
        serially(async () => {
          if (await noteCaptionLook(tabId, message.session_id, message.look)) {
            await refreshLooks();
            await settleClickNotice();
          }
        });
        return;
      case "ping":
        void native.ensure();
        return;
      case "resume":
      case "event":
      case "unloading":
        serially(async () => {
          await apply(context, { kind: "tab_message", tabId, message });
        });
        return;
    }
  });
  port.onDisconnect.addListener(() => {
    // A newer port of the same tab, from a reinjected script, still holds the session.
    if (!tabs.forget(tabId, port)) return;
    const atMs = Date.now();
    serially(async () => {
      await apply(context, { kind: "tab_gone", tabId, atMs });
    });
  });
}

// Only the popup page may stop or resume capture. A content script has a tab.
function isPopupPage(port: chrome.runtime.Port): boolean {
  const sender = port.sender;
  return (
    sender?.id === chrome.runtime.id &&
    sender.tab === undefined &&
    sender.url?.startsWith(chrome.runtime.getURL("popup/")) === true
  );
}

function connectPopup(port: chrome.runtime.Port): void {
  popups.add(port);
  // Opening the popup grants the active tab's stream to tab video.
  tabVideo.onPopupOpened();
  // The popup follows the app's theme, so it asks afresh on each open.
  if (!native.send({ type: "get_appearance" })) void native.ensure();
  port.onMessage.addListener((raw: unknown) => {
    const parsed = popupToWorkerSchema.safeParse(raw);
    if (!parsed.success) return;
    const tabId = parsed.data.tab_id;
    // A Stop is stamped here, so the stop line keeps the press time however late the tab hears it.
    const input: SessionInput =
      parsed.data.type === "stop_recording"
        ? { kind: "stop", tabId, pressedAtMs: Date.now() }
        : { kind: "resume_recording", tabId };
    serially(async () => {
      await apply(context, input);
    });
  });
  port.onDisconnect.addListener(() => {
    popups.delete(port);
    serially(() => closeIfIdle(context));
  });
}

chrome.runtime.onConnect.addListener((port) => {
  if (port.name === POPUP_PORT_NAME) {
    if (isPopupPage(port)) connectPopup(port);
    else port.disconnect();
    return;
  }
  if (port.name === TAB_PORT_NAME) connectTab(port);
});

// The tab's port stays known: its disconnect, in either order with this removal, tells a close
// from a crash (session-book `TabPage`).
chrome.tabs.onRemoved.addListener((tabId) => {
  const atMs = Date.now();
  serially(async () => {
    await apply(context, { kind: "tab_closed", tabId, atMs });
    await forgetCaptionLook(tabId);
  });
});

// Chrome may reset a tab's icon when the tab loads a page.
chrome.tabs.onUpdated.addListener((_tabId, change, tab) => {
  if (change.status === "complete" && tab.url?.startsWith(MEET_ORIGIN) === true) {
    serially(refreshLooks);
  }
});

chrome.storage.onChanged.addListener((changes, area) => {
  // Every change of a session's recording state lands in the stored book.
  if (area === "local" && BOOK_KEY in changes) tabVideo.onBookChanged();
  if (area !== "session") return;
  // Each call_status, the repeated ones too: the toolbar follows the app's problems, and the tab
  // video follows the app's wish and its heartbeat.
  if (CALL_STATUS_KEY in changes) {
    serially(refreshLooks);
    tabVideo.reconcile();
  }
  if (DEBUG_MODE_KEY in changes) for (const port of tabs.ports()) void tellDebugMode(port);
  // A tab video that waits for a click shows on the toolbar until the click comes.
  if (VIDEO_CAPTURE_KEY in changes) serially(refreshLooks);
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === PENDING_END_ALARM) {
    serially(async () => {
      await apply(context, { kind: "pending_due" });
    });
  }
  if (alarm.name === RECONNECT_ALARM) void native.ensure();
  if (alarm.name === CHECK_IN_ALARM) void native.checkIn();
});

// An update or reload orphans the content scripts in open Meet tabs. Inject fresh ones; they
// resume the tab's session from sessionStorage. The old page hook keeps running.
chrome.runtime.onInstalled.addListener((details) => {
  // A fresh install shows as connected in the desktop's Settings without waiting for an alarm.
  void native.checkIn();
  if (details.reason !== "update") return;
  void chrome.tabs.query({ url: MEET_TABS }).then((meetTabs) => {
    for (const tab of meetTabs) {
      if (tab.id === undefined) continue;
      chrome.scripting
        .executeScript({ target: { tabId: tab.id }, files: [CONTENT_SCRIPT_FILE] })
        .catch(() => undefined);
    }
  });
});

function heldTabId(session: Session, isBrowserStart: boolean): number | undefined {
  switch (session.phase) {
    case "attached":
      return session.tabId;
    case "away":
      return isBrowserStart && session.tab.kind === "known" ? session.tab.tabId : undefined;
    case "ended":
      return undefined;
  }
}

// Sessions whose tab no longer exists wait for a restored tab to resume them. After a browser
// start every tab id is new, and Chrome may reuse an old id for another tab, so all count.
async function holdSessionsOfMissingTabs(isBrowserStart: boolean): Promise<void> {
  const book = await readBook();
  const tabIds: number[] = [];
  for (const session of Object.values(book.sessions)) {
    // An away session's tab id is stale after a browser start too, and Chrome may have dropped
    // its pending-end alarm, so it is held again and the alarm set afresh.
    const tabId = heldTabId(session, isBrowserStart);
    if (tabId === undefined) continue;
    const tab = isBrowserStart ? undefined : await chrome.tabs.get(tabId).catch(() => undefined);
    if (tab?.url?.startsWith(MEET_ORIGIN) !== true) tabIds.push(tabId);
  }
  await apply(context, { kind: "tabs_missing", tabIds });
}

chrome.runtime.onStartup.addListener(() => {
  serially(() => holdSessionsOfMissingTabs(true));
  void native.checkIn();
});

// Created only when missing: the worker restarts often, and a fresh create restarts the period.
async function keepCheckInAlarm(): Promise<void> {
  if (await chrome.alarms.get(CHECK_IN_ALARM)) return;
  await chrome.alarms.create(CHECK_IN_ALARM, { periodInMinutes: CHECK_IN_EVERY_MINUTES });
}

void chrome.alarms.create(RECONNECT_ALARM, { periodInMinutes: 0.5 });
void keepCheckInAlarm();
serially(() => holdSessionsOfMissingTabs(false));
serially(refreshLooks);
tabVideo.reconcile();
void native.ensure();
