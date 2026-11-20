// The worker's calls to the offscreen document that records the tab.
import {
  OFFSCREEN_PATH,
  type StartReply,
  startReplySchema,
  type StatusReply,
  statusReplySchema,
  type StopReason,
  type WorkerToOffscreen,
} from "./offscreen-messages";

async function ask(message: WorkerToOffscreen): Promise<unknown> {
  return chrome.runtime.sendMessage(message);
}

export async function ensureOffscreen(): Promise<void> {
  if (await chrome.offscreen.hasDocument()) return;
  await chrome.offscreen.createDocument({
    url: OFFSCREEN_PATH,
    reasons: [chrome.offscreen.Reason.USER_MEDIA, chrome.offscreen.Reason.AUDIO_PLAYBACK],
    justification: "Record the Meet tab's video and play its audio back while it is captured.",
  });
}

export async function closeOffscreen(): Promise<void> {
  if (await chrome.offscreen.hasDocument()) {
    await chrome.offscreen.closeDocument().catch(() => undefined);
  }
}

export async function startOffscreen(
  streamId: string,
  target: { readonly sessionId: string; readonly meetingCode: string },
  captureId: string,
): Promise<StartReply> {
  await ensureOffscreen();
  const reply = await ask({
    target: "offscreen",
    type: "start",
    stream_id: streamId,
    session_id: target.sessionId,
    meeting_code: target.meetingCode,
    capture_id: captureId,
  }).catch(() => undefined);
  const parsed = startReplySchema.safeParse(reply);
  return parsed.success
    ? parsed.data
    : { kind: "refused", error: "the offscreen document did not answer" };
}

/** Resolves once the document sent the capture's last fragment, or at once with no document. */
export async function stopOffscreen(reason: StopReason): Promise<void> {
  if (!(await chrome.offscreen.hasDocument())) return;
  await ask({ target: "offscreen", type: "stop", reason }).catch(() => undefined);
}

export async function offscreenStatus(): Promise<StatusReply> {
  if (!(await chrome.offscreen.hasDocument())) return { kind: "idle" };
  const reply = await ask({ target: "offscreen", type: "status" }).catch(() => undefined);
  const parsed = statusReplySchema.safeParse(reply);
  return parsed.success ? parsed.data : { kind: "idle" };
}
