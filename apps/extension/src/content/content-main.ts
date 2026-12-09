// Content script, isolated world. Connects the page hook, the call tracker, the worker port and
// the popup. Events go to the worker as they happen. Debug material (failed frames, page
// snapshots) and telemetry go the same way but are never queued.
import { recordingResumed, recordingStopped } from "../shared/call-events";
import { HOOK_READY_EVENT, PAGE_EVENT } from "../shared/names";
import { meetSettingsSchema } from "../shared/native-messages";
import { MEET_SETTINGS_KEY } from "../shared/worker-state";
import {
  type Notice,
  type PageMessage,
  type PageTelemetry,
  pageMessageSchema,
  parseDetail,
  postToPage,
} from "../shared/page-messages";
import {
  type Capture,
  isRefused,
  popupToTabSchema,
  type WorkerToTab,
} from "../shared/tab-messages";
import { CallTracker } from "./call-tracker";
import { HeldTelemetry } from "./captions-press";
import { installCaptionBoxHider } from "./dom-readers";
import { SnapshotRequests } from "./snapshot";
import { tabStatus } from "./tab-status";
import { WorkerPort } from "./worker-port";

const CHECK_MS = 1000;
const KEEPALIVE_MS = 20_000;
const CONTENT_GUARD = "__lifefsMeetContentStarted";
// Failed frames sent to the app per session.
const FAILED_FRAMES_SENT = 20;

const telemetry = new HeldTelemetry();
let setHiding: (isHiding: boolean) => void = () => undefined;
const port = new WorkerPort(onWorkerMessage, shutDown);
const tracker = new CallTracker(port, telemetry);
const snapshots = new SnapshotRequests(port, tracker);
const failedFramesSent = new Map<string, number>();
let debugModeUntilMs = 0;
let lastPingMs = 0;

function tellHookDebugMode(): void {
  postToPage({ t: "debug_mode", until_ms: debugModeUntilMs });
}

function onWorkerMessage(message: WorkerToTab): void {
  const sessionId = tracker.session?.sessionId;
  switch (message.type) {
    case "recording_state":
      if (sessionId === message.session_id) tracker.setRecording(message.capture);
      return;
    case "recording_changed":
      if (sessionId === message.session_id) {
        // The marker goes first, so a roster sent on resume lands after the server's resume. It
        // carries the worker's time of the change, so a Stop heard after a reload keeps the time
        // of its press.
        const marker = captureMarker(tracker.recording, message.capture, message.at_ms);
        if (marker) tracker.session?.send(marker);
        tracker.setRecording(message.capture);
      }
      return;
    case "snapshot_request":
      if (sessionId === message.session_id) snapshots.request(message.session_id);
      return;
    case "debug_mode":
      debugModeUntilMs = message.until_ms;
      tellHookDebugMode();
      return;
    case "app_connected":
      tracker.forgetHealth();
      return;
    case "session_ended":
      if (sessionId === message.session_id) tracker.dropSession();
      return;
    case "stored":
      port.noteStored(message.session_id, message.n);
      return;
  }
}

function forwardTelemetry(message: PageTelemetry): void {
  // A refused call takes no counters, now or with the next session.
  if (isRefused(tracker.recording)) return;
  telemetry.add(message.events);
  // Counters and frames outside a call have no call to land in yet.
  const session = tracker.session;
  if (!session) return;
  port.post({
    type: "telemetry",
    session_id: session.sessionId,
    at_ms: message.at_ms,
    channels: message.channels,
    events: telemetry.take(),
    // Raw frames hold the call's speech, which a stopped call must not send. The
    // worker checks again when it relays them.
    frames: tracker.recording === "capturing" ? message.frames : [],
  });
}

function onNotice(notice: Notice): void {
  const session = tracker.session;
  switch (notice.kind) {
    case "self_removed":
      tracker.noteSelfRemoved();
      return;
    case "parse_gap":
      tracker.follow({
        kind: "parse_gap",
        atMs: Date.now(),
        channel: notice.channel,
        parseFailures: notice.parse_failures,
        detail: notice.detail,
        isInCall: session !== undefined,
      });
      return;
    case "frame_failed": {
      // Only caption frame failures help debug a call that does not record. A chat or roster
      // frame with nothing to read is common, and its bytes hold chat.
      const isCaptionChannel = notice.channel === "captions" || notice.channel === "captions_v2";
      if (!session || !isCaptionChannel) return;
      const sent = failedFramesSent.get(session.sessionId) ?? 0;
      if (sent >= FAILED_FRAMES_SENT) return;
      failedFramesSent.set(session.sessionId, sent + 1);
      port.post({
        type: "frame_failed",
        session_id: session.sessionId,
        at: new Date(notice.at_ms).toISOString(),
        channel: notice.channel,
        reason: notice.reason,
        skeleton: notice.skeleton,
        byte_length: notice.byte_length,
        bytes_base64: notice.bytes_base64,
      });
      return;
    }
  }
}

function onPageMessage(message: PageMessage): void {
  switch (message.t) {
    case "hook_state":
      tracker.follow({
        kind: "hook_state",
        channelsOpenedAtMs: message.caption_channels_opened_at,
      });
      tracker.noteMeetingConnection(message.meeting_connection, Date.now());
      return;
    case "reading":
      tracker.onReading("channel", message.reading);
      return;
    case "notice":
      onNotice(message.notice);
      return;
    case "page_snapshot":
      snapshots.finishAll(message.page);
      return;
    case "telemetry":
      forwardTelemetry(message);
      return;
    case "caption_channel_failed":
      tracker.follow({ kind: "channel_open_failed", label: message.label, error: message.error });
      return;
  }
}

function askHookToTalk(): void {
  postToPage({ t: "listen" });
  tellHookDebugMode();
}

// A live call keeps WebRTC busy, so Chrome does not throttle this timer below once a second.
// Events never wait for it: they are sent as they arrive.
function check(): void {
  if (!chrome.runtime.id) {
    port.loseContext();
    return;
  }
  const nowMs = Date.now();
  port.connect(tracker.session?.sessionId);
  if (port.isConnected && nowMs - lastPingMs >= KEEPALIVE_MS) {
    lastPingMs = nowMs;
    port.post({ type: "ping" });
    const sessionId = tracker.session?.sessionId;
    if (sessionId !== undefined) tracker.captionLook.post(sessionId);
  }
  tracker.check(nowMs);
}

let checkTimer: ReturnType<typeof setInterval> | undefined;

function shutDown(): void {
  clearInterval(checkTimer);
  tracker.domCaptions.stop();
  setHiding(false);
}

function takeSettings(stored: unknown): void {
  const settings = meetSettingsSchema.safeParse(stored);
  if (settings.success) setHiding(settings.data.hide_captions);
}

function start(): void {
  setHiding = installCaptionBoxHider();
  checkTimer = setInterval(check, CHECK_MS);
  chrome.storage.local
    .get(MEET_SETTINGS_KEY)
    .then((stored) => {
      takeSettings(stored[MEET_SETTINGS_KEY]);
    })
    .catch(() => undefined);
  chrome.storage.onChanged.addListener((changes, area) => {
    const change = changes[MEET_SETTINGS_KEY];
    if (area === "local" && change) takeSettings(change.newValue);
  });
  chrome.runtime.onMessage.addListener((raw: unknown, _sender, reply) => {
    if (!popupToTabSchema.safeParse(raw).success) return false;
    reply(tabStatus(tracker));
    return false;
  });
  document.addEventListener(PAGE_EVENT, (event) => {
    if (!port.isContextValid) return;
    const message = parseDetail(event, pageMessageSchema);
    if (message) onPageMessage(message);
  });
  document.addEventListener(HOOK_READY_EVENT, askHookToTalk);
  // Capture phase: Meet may stop the click before it bubbles.
  document.addEventListener(
    "click",
    (event) => {
      tracker.noteClick(event.target);
    },
    true,
  );
  window.addEventListener("pagehide", () => {
    tracker.session?.store(Date.now());
    tracker.noteUnloading(Date.now());
  });
  askHookToTalk();
  port.connect(undefined);
}

// The manifest injects this script at load, and the worker injects it again after an update.
// One copy per isolated world.
if (Reflect.get(globalThis, CONTENT_GUARD) !== true) {
  Reflect.set(globalThis, CONTENT_GUARD, true);
  start();
}

// A Stop or Resume of the user's own is an event; a refusal is not, since the host refuses every
// event of the session. The worker sends "capturing" only for a Resume, and a desktop Resume can
// reach a tab that never heard the Stop the server recorded, so a capturing tab says it resumed
// too. A refused tab stays refused.
function captureMarker(before: Capture, after: Capture, atMs: number) {
  switch (after) {
    case "stopped":
      return recordingStopped(atMs);
    case "capturing":
      return isRefused(before) ? null : recordingResumed(atMs);
    case "declined":
    case "unjudged":
      return null;
  }
}
