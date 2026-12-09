import type { CheckOutcome } from "./checks";
import type { CallEventRow, DesktopLogLine } from "./app-evidence";

// Checks that need the run's own dev app: chat timing, stop and resume, tab video with the
// shortcut press, and Meet's caption box staying hidden.

export const CHAT_DEADLINE_MS = 15_000;
export const SHORTCUT_PRESS_MESSAGE = "pressed the record tab video shortcut into the browser";
const SHORTCUT_SKIP_MESSAGE = "the record tab video shortcut was not pressed";
const MIN_CAPTIONS_AFTER_RESUME = 3;

export interface ChatSend {
  readonly fillStartedAtUtc: string;
  readonly sentAtUtc: string;
  readonly text: string;
}

export interface AppRunEvidence {
  readonly chat: ChatSend;
  readonly events: readonly CallEventRow[];
  readonly desktopLog: readonly DesktopLogLine[];
  readonly videoFragmentCount: number;
  // Whether a text field on the Meet page took the press as typed text (Option+Shift+V types "◊").
  readonly hasPressTypedText: boolean;
}

const outcome = (name: string, isPassing: boolean, detail: string): CheckOutcome => ({
  name,
  isPassing,
  detail,
});

const atMs = (utc: string): number => Date.parse(utc);

function chatTiming(evidence: AppRunEvidence): CheckOutcome {
  const arrived = evidence.events.find(
    (event) => event.kind === "chat" && event.text === evidence.chat.text,
  );
  if (!arrived)
    return outcome("chat time within 15 s of sending", false, "the chat line never arrived");
  // The fill and the Enter press each take seconds, so the send is bounded by the times around them.
  const isNotBeforeSend = atMs(arrived.atUtc) >= atMs(evidence.chat.fillStartedAtUtc) - 1000;
  const lagMs = atMs(arrived.atUtc) - atMs(evidence.chat.sentAtUtc);
  return outcome(
    "chat time within 15 s of sending",
    isNotBeforeSend && lagMs < CHAT_DEADLINE_MS,
    `${arrived.atUtc}, ${String(lagMs)} ms after the send`,
  );
}

function stopAndResume(evidence: AppRunEvidence): CheckOutcome[] {
  const stopped = evidence.events.find((event) => event.kind === "recording_stopped");
  const resumed = evidence.events.find((event) => event.kind === "recording_resumed");
  const captionsAfterResume = resumed
    ? evidence.events.filter(
        (event) => event.kind === "caption" && atMs(event.atUtc) > atMs(resumed.atUtc),
      ).length
    : 0;
  return [
    outcome(
      "stop then resume logged in order",
      stopped !== undefined && resumed !== undefined && atMs(stopped.atUtc) < atMs(resumed.atUtc),
      `stopped ${stopped?.atUtc ?? "never"}, resumed ${resumed?.atUtc ?? "never"}`,
    ),
    outcome(
      "captions return after resume",
      captionsAfterResume >= MIN_CAPTIONS_AFTER_RESUME,
      `${String(captionsAfterResume)} captions after recording_resumed`,
    ),
  ];
}

function tabVideoAndShortcut(evidence: AppRunEvidence): CheckOutcome[] {
  const presses = evidence.desktopLog.filter((line) => line.body === SHORTCUT_PRESS_MESSAGE);
  const skipKinds = evidence.desktopLog
    .filter((line) => line.body === SHORTCUT_SKIP_MESSAGE)
    .map((line) => line.errorKind ?? "unknown");
  return [
    outcome(
      "the app pressed the video shortcut with no click",
      presses.length > 0,
      presses.length > 0
        ? `${String(presses.length)} presses`
        : `skips: ${JSON.stringify(skipKinds)}`,
    ),
    outcome(
      "the shortcut typed nothing into the page",
      !evidence.hasPressTypedText,
      evidence.hasPressTypedText ? "a lozenge reached a text field" : "no text field changed",
    ),
    outcome(
      "tab video fragments written",
      evidence.videoFragmentCount > 0,
      `${String(evidence.videoFragmentCount)} fragments`,
    ),
  ];
}

function captionBoxHidden(evidence: AppRunEvidence): CheckOutcome {
  const healths = evidence.events.filter((event) => event.kind === "health");
  // The captions button may read on; only what is on screen matters.
  const isAlwaysHidden =
    healths.length > 0 && healths.every((event) => event.isCaptionBoxShown === false);
  return outcome(
    "Meet's caption box never showed",
    isAlwaysHidden,
    `${String(healths.length)} health lines`,
  );
}

export function evaluateAppRun(evidence: AppRunEvidence): CheckOutcome[] {
  return [
    chatTiming(evidence),
    ...stopAndResume(evidence),
    ...tabVideoAndShortcut(evidence),
    captionBoxHidden(evidence),
  ];
}
