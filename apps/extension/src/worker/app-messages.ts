// What the worker does with each message from the desktop app.
import { z } from "zod";
import type { ExtensionMessage } from "../gen/ExtensionMessage";
import type { AppMessage, RejectionReason } from "../shared/native-messages";
import { APPEARANCE_KEY, DEBUG_MODE_KEY } from "../shared/worker-state";
import { noteError } from "./error-log";
import { apply } from "./session-runner";
import { refreshLooks, serially, type WorkerContext } from "./worker-context";
import { readBook, readLocalValue, removeAcked, unacked } from "./worker-storage";

const SETTINGS_KEY = "settings";
const RELOADED_FOR_KEY = "reloaded_for";

// The folder version to reload for once no call is open.
let pendingReloadFor: string | undefined;

async function resendUnacked(context: WorkerContext): Promise<void> {
  context.native.replay(await unacked());
}

/** The host's answer to one event. */
type Verdict = "acked" | RejectionReason;

// A title refused as invalid would be refused again, and a stopped session records no title, so
// only a pause refusal asks for a resend.
function titleVerdictOf(verdict: Verdict): "acked" | "refused" | undefined {
  switch (verdict) {
    case "acked":
      return "acked";
    case "paused":
      return "refused";
    case "stopped":
    case "invalid":
      return undefined;
  }
}

// A pause or a Stop refusal is the host's gate doing its job: every call that starts paused has
// its `titled` refused. Only an event the host can never store is a fault.
function noteRejection(message: Extract<AppMessage, { type: "rejected" }>): void {
  switch (message.reason) {
    case "paused":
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
  const titleVerdict = titleVerdictOf(verdict);
  if (acked?.event.kind === "titled" && titleVerdict !== undefined) {
    await apply(context, { kind: "title_delivered", sessionId, verdict: titleVerdict });
  }
  // Only a call_ended ack can make the worker idle, so only it pays for the full check.
  if (acked?.event.kind !== "call_ended") return;
  await refreshLooks();
  await closeIfIdle(context);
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
async function noteFolderVersion(folderVersion: string | null | undefined): Promise<void> {
  if (!folderVersion || folderVersion === chrome.runtime.getManifest().version) return;
  const reloadedFor = await readLocalValue(RELOADED_FOR_KEY, z.string());
  if (reloadedFor !== folderVersion) pendingReloadFor = folderVersion;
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

function onWelcome(context: WorkerContext, message: Extract<AppMessage, { type: "welcome" }>) {
  console.info("lifefs-meet: app", message.app_version);
  if (message.settings) void chrome.storage.local.set({ [SETTINGS_KEY]: message.settings });
  serially(() => noteFolderVersion(message.folder_version));
  serially(() => resendUnacked(context));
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
      void chrome.storage.local.set({ [SETTINGS_KEY]: message.settings });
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
    case "call_status":
      serially(() => onCallStatus(context, message));
      return;
    case "stop_session":
      serially(() => onStopSession(context, message));
      return;
    // The port layer handles a protocol_mismatch before this switch.
    case "protocol_mismatch":
    case "app_unavailable":
    case "pong":
      return;
  }
}

function switchInput(
  state: Extract<AppMessage, { type: "call_status" }>["state"],
): "desktop_paused" | "desktop_resumed" {
  switch (state) {
    case "paused":
      return "desktop_paused";
    case "recording":
      return "desktop_resumed";
  }
}

async function onCallStatus(
  context: WorkerContext,
  message: Extract<AppMessage, { type: "call_status" }>,
): Promise<void> {
  await apply(context, { kind: switchInput(message.state), sessionId: message.session_id });
  const applied: ExtensionMessage = {
    type: "call_status_applied",
    session_id: message.session_id,
    state: message.state,
  };
  context.native.send(applied);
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
