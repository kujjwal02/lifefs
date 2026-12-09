// What the worker does with each message from the desktop app.
import { isKnownZone, UTC_ZONE } from "@lifefs/ui";
import { z } from "zod";
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import type { MeetSettings } from "../gen/MeetSettings";
import type { AppMessage, RejectionReason } from "../shared/native-messages";
import { APPEARANCE_KEY, DEBUG_MODE_KEY, MEET_SETTINGS_KEY } from "../shared/worker-state";
import { storeCallStatus } from "./call-status";
import { noteError } from "./error-log";
import { forgetSentPagesAway, reportPagesAway } from "./pages-away";
import { apply } from "./session-runner";
import { refreshLooks, serially, type WorkerContext } from "./worker-context";
import { readBook, readLocalValue, removeAcked, removeQueued, unacked } from "./worker-storage";

const RELOADED_FOR_KEY = "reloaded_for";
// The last zone name this browser refused, so the refusal is noted once per name, not at each
// welcome. Local storage, since the worker stops and starts many times an hour.
const REFUSED_ZONE_KEY = "refused_time_zone";

// The folder version to reload for once no call is open.
let pendingReloadFor: string | undefined;

async function resendUnacked(context: WorkerContext): Promise<void> {
  context.native.replay(await unacked());
}

/** The host's answer to one event. */
type Verdict = "acked" | RejectionReason;

// A decline, an unjudged session or a Stop refusal is the host's gate doing its job. Only an
// event the host can never store is a fault.
function noteRejection(message: Extract<AppMessage, { type: "rejected" }>): void {
  switch (message.reason) {
    case "declined":
    case "unjudged":
    case "stopped":
      console.debug("lifefs-meet: the app held back event", message.seq, message.reason);
      return;
    case "invalid":
      console.error("lifefs-meet: the app rejected event", message.seq, message.reason);
      void noteError({ kind: "event_rejected", seq: message.seq, session_id: message.session_id });
      return;
  }
}

// seq counts one session's events, so an ack names the event by (session_id, seq).
async function onAck(context: WorkerContext, sessionId: string, seq: number, verdict: Verdict) {
  const acked = await removeAcked(sessionId, seq);
  await context.native.noteAck();
  await followVerdict(context, sessionId, verdict);
  // Only a call_ended ack can make the worker idle, so only it pays for the full check.
  if (acked?.event.kind !== "call_ended") return;
  await refreshLooks();
  await closeIfIdle(context);
}

// A refused session records nothing for its whole life, so the events still queued for it would
// only be refused again on the next replay. Its call_ended may be among them, when the call ended
// before the first refusal came, and then no later answer runs the idle check.
async function followVerdict(context: WorkerContext, sessionId: string, verdict: Verdict) {
  switch (verdict) {
    case "declined":
    case "unjudged":
      await apply(context, { kind: "refused", sessionId, refusal: verdict });
      await removeQueued(sessionId);
      await closeIfIdle(context);
      return;
    case "acked":
    case "stopped":
    case "invalid":
      return;
  }
}

export async function closeIfIdle(context: WorkerContext): Promise<void> {
  await context.native.closeIfIdle();
  if (context.native.isWelcomed) return;
  await chrome.storage.session.remove(DEBUG_MODE_KEY);
  await reloadIfPending();
}

// The app stamps the extension folder with its version and sends it in welcome. Chrome reads new
// files only on a reload, and a reload mid-call would orphan the Meet tab's content scripts, so
// the reload waits for idle. Once per folder version, so an unmanaged folder does not loop.
async function noteFolderVersion(folderVersion: string | null): Promise<void> {
  if (!folderVersion || folderVersion === chrome.runtime.getManifest().version) return;
  const reloadedFor = await readLocalValue(RELOADED_FOR_KEY, z.string());
  if (reloadedFor !== folderVersion) pendingReloadFor = folderVersion;
}

// A host on another protocol records nothing from this extension, so no call needs the reload to
// wait: a folder the app copied in its update is loaded at once, once per folder version.
export function reloadForMismatch(folderVersion: string | null | undefined): void {
  serially(async () => {
    await noteFolderVersion(folderVersion ?? null);
    await reloadIfPending();
  });
}

async function reloadIfPending(): Promise<void> {
  if (pendingReloadFor === undefined) return;
  console.info("lifefs-meet: reloading for folder version", pendingReloadFor);
  await chrome.storage.local.set({ [RELOADED_FOR_KEY]: pendingReloadFor });
  chrome.runtime.reload();
}

async function requestSnapshots(context: WorkerContext, sessionIds: readonly string[]) {
  const book = await readBook();
  for (const [sessionId, session] of Object.entries(book.sessions)) {
    if (session.phase === "attached" && sessionIds.includes(sessionId)) {
      context.tabs.tell(session.tabId, { type: "snapshot_request", session_id: sessionId });
    }
  }
}

/** Stores the settings for the tab and the popup. The one check of `time_zone`: the host's zone
 * database and Chrome's can differ, and a zone Chrome lacks would stop the popup's clock. */
async function storeSettings(settings: MeetSettings): Promise<void> {
  if (isKnownZone(settings.time_zone)) {
    await chrome.storage.local.set({ [MEET_SETTINGS_KEY]: settings });
    await chrome.storage.local.remove(REFUSED_ZONE_KEY);
    return;
  }
  await chrome.storage.local.set({ [MEET_SETTINGS_KEY]: { ...settings, time_zone: UTC_ZONE } });
  const refused = await readLocalValue(REFUSED_ZONE_KEY, z.string());
  if (refused === settings.time_zone) return;
  console.warn("lifefs-meet: settings.time_zone is not a zone this browser knows; showing UTC");
  await chrome.storage.local.set({ [REFUSED_ZONE_KEY]: settings.time_zone });
  await noteError({ kind: "time_zone_unknown" });
}

function onWelcome(context: WorkerContext, message: Extract<AppMessage, { type: "welcome" }>) {
  console.info("lifefs-meet: app", message.app_version);
  serially(() => storeSettings(message.settings));
  serially(() => noteFolderVersion(message.folder_version));
  serially(() => resendUnacked(context));
  forgetSentPagesAway();
  serially(async () => {
    reportPagesAway(context, await readBook());
  });
  // A check-in opens the port with no work; it closes once the host has the hello.
  serially(() => closeIfIdle(context));
  context.native.send({ type: "get_appearance" });
  // A restarted app has no health for the calls; each tab resends its own.
  context.tabs.tellAll({ type: "app_connected" });
}

export function onAppMessage(context: WorkerContext, message: AppMessage): void {
  switch (message.type) {
    case "welcome":
      onWelcome(context, message);
      return;
    case "ack":
      serially(() => onAck(context, message.session_id, message.seq, "acked"));
      return;
    case "rejected":
      noteRejection(message);
      serially(() => onAck(context, message.session_id, message.seq, message.reason));
      return;
    case "settings":
      serially(() => storeSettings(message.settings));
      return;
    case "debug_mode":
      void (message.until === null
        ? chrome.storage.session.remove(DEBUG_MODE_KEY)
        : chrome.storage.session.set({ [DEBUG_MODE_KEY]: message.until }));
      return;
    case "snapshot_request":
      serially(() => requestSnapshots(context, message.session_ids));
      return;
    case "appearance":
      void chrome.storage.session.set({ [APPEARANCE_KEY]: message.appearance });
      return;
    case "stop_session":
      serially(() => onStopSession(context, message));
      return;
    case "resume_session":
      serially(() => onResumeSession(context, message));
      return;
    case "call_status":
      // The toolbar and the tab video follow the stored status's change.
      serially(() => storeCallStatus(message.calls));
      return;
    // The port layer handles a protocol_mismatch before this switch.
    case "protocol_mismatch":
    case "app_unavailable":
    case "pong":
      return;
  }
}

// Confirms only after the book is stored: the host keeps the stop until this arrives, and the
// next host sends it again when the port closes first. The book holds the applied id, so that
// repeat changes nothing.
async function onStopSession(
  context: WorkerContext,
  message: Extract<AppMessage, { type: "stop_session" }>,
): Promise<void> {
  await apply(context, {
    kind: "stop_session",
    sessionId: message.session_id,
    requestId: message.request_id,
  });
  const applied: ExtensionMessage = {
    type: "stop_applied",
    session_id: message.session_id,
    request_id: message.request_id,
  };
  context.native.send(applied);
}

// As `onStopSession`, for the desktop's Resume.
async function onResumeSession(
  context: WorkerContext,
  message: Extract<AppMessage, { type: "resume_session" }>,
): Promise<void> {
  await apply(context, {
    kind: "resume_session",
    sessionId: message.session_id,
    requestId: message.request_id,
  });
  const applied: ExtensionMessage = {
    type: "resume_applied",
    session_id: message.session_id,
    request_id: message.request_id,
  };
  context.native.send(applied);
}
