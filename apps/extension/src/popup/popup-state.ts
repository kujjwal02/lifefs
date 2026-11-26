// What the popup shows, read fresh each second: the active tab's call from its content script,
// and the queue, the link and the appearance from the worker's storage.
import { useEffect, useState } from "react";
import {
  appearanceSchema,
  type Appearance,
  linkStatusSchema,
  type LinkStatus,
} from "../shared/native-messages";
import { MEET_ORIGIN, POPUP_PORT_NAME } from "../shared/names";
import { type TabStatus, tabStatusSchema } from "../shared/tab-messages";
import { tabCaptureSchema } from "../tab-video/capture-rules";
import {
  APPEARANCE_KEY,
  ERROR_KINDS_KEY,
  type ErrorRecord,
  errorRecordsSchema,
  LINK_KEY,
  type PopupToWorker,
  VIDEO_CAPTURE_KEY,
} from "../shared/worker-state";

const REFRESH_MS = 1000;

/** What the tab video does for the popup's tab. */
export type TabVideo = "starting" | "recording" | "needs_click" | "failed" | "off";

export type TabView =
  | { readonly kind: "loading" }
  | { readonly kind: "not_meet" }
  /** A Meet tab whose content script did not answer: opened before the extension loaded. */
  | { readonly kind: "no_answer"; readonly tabId: number }
  | { readonly kind: "meet"; readonly tabId: number; readonly status: TabStatus };

export interface PopupView {
  readonly tab: TabView;
  /** Undefined until the worker first tries the app. */
  readonly link: LinkStatus | undefined;
  readonly appearance: Appearance;
  readonly unackedLines: number;
  readonly video: TabVideo;
  readonly errors: readonly ErrorRecord[];
  /** When this view was read; relative times count from it. */
  readonly readAtMs: number;
}

const initialView: PopupView = {
  tab: { kind: "loading" },
  link: undefined,
  appearance: "system",
  unackedLines: 0,
  video: "off",
  errors: [],
  readAtMs: 0,
};

async function readTab(): Promise<TabView> {
  const [active] = await chrome.tabs.query({ active: true, currentWindow: true });
  const tabId = active?.id;
  if (tabId === undefined || active?.url?.startsWith(MEET_ORIGIN) !== true)
    return { kind: "not_meet" };
  const answer: unknown = await chrome.tabs
    .sendMessage(tabId, { type: "get_status" })
    .catch(() => undefined);
  const parsed = tabStatusSchema.safeParse(answer);
  return parsed.success
    ? { kind: "meet", tabId, status: parsed.data }
    : { kind: "no_answer", tabId };
}

function videoOf(stored: unknown, tab: TabView): TabVideo {
  const capture = tabCaptureSchema.safeParse(stored);
  if (!capture.success || tab.kind !== "meet") return "off";
  switch (capture.data.kind) {
    case "starting":
    case "recording":
    case "needs_click":
    case "failed":
      return capture.data.target.tabId === tab.tabId ? capture.data.kind : "off";
    case "idle":
      return "off";
  }
}

async function countUnacked(sessionId: string): Promise<number> {
  const prefix = `q:${sessionId}:`;
  const keys = await chrome.storage.local.getKeys();
  return keys.filter((key) => key.startsWith(prefix)).length;
}

async function readView(): Promise<PopupView> {
  const tab = await readTab();
  const stored = await chrome.storage.session.get([
    LINK_KEY,
    APPEARANCE_KEY,
    ERROR_KINDS_KEY,
    VIDEO_CAPTURE_KEY,
  ]);
  const link = linkStatusSchema.safeParse(stored[LINK_KEY]);
  const appearance = appearanceSchema.safeParse(stored[APPEARANCE_KEY]);
  const errors = errorRecordsSchema.safeParse(stored[ERROR_KINDS_KEY]);
  const isInCall = tab.kind === "meet" && tab.status.kind === "in_call";
  return {
    tab,
    link: link.success ? link.data : undefined,
    // Without the app, the popup follows the system theme.
    appearance:
      appearance.success && link.success && link.data.kind === "connected"
        ? appearance.data
        : "system",
    unackedLines: isInCall ? await countUnacked(tab.status.session_id) : 0,
    video: videoOf(stored[VIDEO_CAPTURE_KEY], tab),
    errors: errors.success ? errors.data : [],
    readAtMs: Date.now(),
  };
}

/** The popup's view, and a sender for stop and resume. The port also keeps the app link open. */
export function usePopupView(): readonly [PopupView, (request: PopupToWorker) => void] {
  const [view, setView] = useState(initialView);
  const [port] = useState(() => chrome.runtime.connect({ name: POPUP_PORT_NAME }));
  useEffect(() => {
    let isOpen = true;
    const refresh = () => {
      void readView().then((next) => {
        if (isOpen) setView(next);
      });
    };
    refresh();
    const timer = setInterval(refresh, REFRESH_MS);
    return () => {
      isOpen = false;
      clearInterval(timer);
    };
  }, []);
  return [
    view,
    (request) => {
      port.postMessage(request);
    },
  ] as const;
}
