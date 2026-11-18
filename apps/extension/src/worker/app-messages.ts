// What the worker does with each message from the desktop app.
import { z } from "zod";
import type { AppMessage } from "../shared/native-messages";
import { APPEARANCE_KEY, DEBUG_MODE_KEY } from "../shared/worker-state";
import { noteError } from "./error-log";
import {
  forgetSentPagesAway,
  refreshLooks,
  sendPagesAway,
  serially,
  type WorkerContext,
} from "./worker-context";
import { readBook, readLocalValue, removeAcked, sessionOfSeq, unacked } from "./worker-storage";

const SETTINGS_KEY = "settings";
const RELOADED_FOR_KEY = "reloaded_for";

// The folder version to reload for once no call is open.
let pendingReloadFor: string | undefined;

// The app forgets stops and away pages when it restarts; the book still holds them.
async function resendBookState(context: WorkerContext): Promise<void> {
  const book = await readBook();
  for (const [sessionId, session] of Object.entries(book.sessions)) {
    if (session.phase !== "ended" && session.recording.kind === "stopped") {
      context.native.send({ type: "stop_recording", session_id: sessionId });
    }
  }
  sendPagesAway(context, book);
}

async function resendUnacked(context: WorkerContext): Promise<void> {
  for (const message of await unacked()) context.native.send(message);
}

// seq counts one session's events. Until the host's ack names the session, an ack whose seq
// several sessions hold removes nothing; the event is resent and the host stores it once.
async function onAck(context: WorkerContext, sessionId: string | undefined, seq: number) {
  const owner = sessionId ?? (await sessionOfSeq(seq));
  if (owner === undefined) return;
  const acked = await removeAcked(owner, seq);
  await context.native.noteAck();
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
  forgetSentPagesAway();
  serially(() => resendUnacked(context));
  serially(() => resendBookState(context));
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
      serially(() => onAck(context, message.session_id, message.seq));
      return;
    case "rejected":
      console.error("lifefs-meet: the app rejected event", message.seq, message.reason);
      void noteError({
        kind: "event_rejected",
        seq: message.seq,
        ...(message.session_id === undefined ? {} : { session_id: message.session_id }),
      });
      serially(() => onAck(context, message.session_id, message.seq));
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
    case "app_unavailable":
    case "pong":
      return;
  }
}
