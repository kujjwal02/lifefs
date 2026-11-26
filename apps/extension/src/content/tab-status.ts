// The tab's call as the popup shows it: title, counts and what the caption readers are doing.
import type { CaptionStatus, TabStatus } from "../shared/tab-messages";
import { CAPTION_PRESSES, pressCount } from "./caption-presses";
import type { CaptionSourceState } from "./caption-source";
import type { CallTracker } from "./call-tracker";
import { liveTitle } from "./tab-session";

function captionStatus(source: CaptionSourceState): CaptionStatus {
  switch (source.source) {
    case "channel":
    case "dom":
      return { kind: "capturing", source: source.source };
    case "none": {
      const openedAtMs = source.channels.kind === "open" ? source.channels.openedAtMs : 0;
      return {
        kind: "waiting",
        presses: pressCount(source),
        max_presses: CAPTION_PRESSES,
        waiting_since_ms: Math.max(source.pageStartedMs, openedAtMs),
      };
    }
  }
}

export function tabStatus(tracker: CallTracker): TabStatus {
  const session = tracker.session;
  if (!session) return { kind: "no_call" };
  const stored = session.session;
  const source = tracker.captionSource;
  return {
    kind: "in_call",
    session_id: stored.session_id,
    meeting_code: stored.meeting_code,
    title: liveTitle(stored),
    started_ms: stored.started_ms,
    capture: tracker.recording,
    captions: captionStatus(source),
    caption_look: tracker.captionLook.look,
    last_caption_ms: session.lastCaptionMs,
    caption_problems: [...tracker.captionLook.problems],
    caption_lines: stored.caption_lines,
    chat_lines: stored.chat_lines,
    people: session.people,
    caption_source: {
      source: source.source,
      parse_failures: source.parseFailures,
      frames: source.frames,
      channels: source.channels.kind,
      presses: pressCount(source),
      channel_reopens: source.press.channelReopens,
      control_answer: source.controlAnswer,
      is_dom_reader_attached: tracker.domCaptions.isAttached(),
    },
  };
}
