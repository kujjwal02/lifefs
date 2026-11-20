// The captions notice policy (decision 92), a part of the caption source step. Pure: no DOM, no
// clock. When the policy has spent every press and channel reopen and the captions control still
// does not read on, or the call has run 2 min with no caption from any reader, the page shows a
// notice asking the user to turn captions on by hand. When Meet itself refuses captions, the
// notice says so instead, since a press by hand cannot help. The notice goes when the control
// reads on or a caption arrives from either reader, and the user can dismiss it for the call.
import type { CaptionFact } from "./caption-source";

/** Which notice the page shows. */
export type NoticeReason = "turn_on" | "refused";

export type CaptionNotice =
  | { readonly kind: "none" }
  | { readonly kind: "shown"; readonly reason: NoticeReason }
  | { readonly kind: "dismissed" };

/** What the content script does with the notice in the page now. */
export type NoticeAction =
  | { readonly kind: "keep" }
  | { readonly kind: "show"; readonly reason: NoticeReason }
  | { readonly kind: "remove" };

/** What the notice policy reads of the caption source state after a fact. */
interface SourceView {
  /** The source step has no press or channel reopen left, and the control never read on. */
  readonly isPressingSpent: boolean;
  /** Channel captions stream, or either reader read a caption in this call. */
  readonly isCaptionHeard: boolean;
  /** Meet showed its captions control disabled after the call loaded. */
  readonly isRefused: boolean;
  /** The call is past its bound with no caption from either reader. */
  readonly isCaptionsAbsent: boolean;
}

interface NoticeTick extends SourceView {
  readonly isCapturing: boolean;
  readonly isCaptionsOn: boolean;
}

/** The facts that move the notice. Every other caption fact leaves it as it is. */
type NoticeFact =
  | { readonly kind: "tick"; readonly tick: NoticeTick }
  | { readonly kind: "dismissed" }
  | { readonly kind: "call_changed" }
  | { readonly kind: "unchanged" };

export const noNotice: CaptionNotice = { kind: "none" };

/** The notice fact a caption fact makes. */
function noticeFactOf(fact: CaptionFact, view: SourceView): NoticeFact {
  switch (fact.kind) {
    case "tick":
      return {
        kind: "tick",
        tick: {
          ...view,
          isCapturing: fact.isCapturing,
          isCaptionsOn: fact.isCaptionsOn,
        },
      };
    case "notice_dismissed":
      return { kind: "dismissed" };
    case "call_began":
    case "call_ended":
    case "session_dropped":
    case "capture_refused":
      return { kind: "call_changed" };
    case "hook_state":
    case "channel_open_failed":
    case "caption_read":
    case "parse_gap":
    case "captions_requested":
    case "channels_reopen_requested":
      return { kind: "unchanged" };
  }
}

function wantedReason(tick: NoticeTick): NoticeReason | "none" {
  // A stopped or refused call is the user's choice or the host's; lifefs asks nothing of them.
  if (!tick.isCapturing || tick.isCaptionsOn || tick.isCaptionHeard) return "none";
  if (tick.isRefused) return "refused";
  // A call with no caption at all gets the notice whatever the channels and presses did.
  return tick.isPressingSpent || tick.isCaptionsAbsent ? "turn_on" : "none";
}

function nextNotice(notice: CaptionNotice, fact: NoticeFact): CaptionNotice {
  switch (fact.kind) {
    case "unchanged":
      return notice;
    // Each call starts with no notice, and a dismissal holds for its call only.
    case "call_changed":
      return noNotice;
    case "dismissed":
      return notice.kind === "shown" ? { kind: "dismissed" } : notice;
    case "tick": {
      if (notice.kind === "dismissed") return notice;
      const reason = wantedReason(fact.tick);
      return reason === "none" ? noNotice : { kind: "shown", reason };
    }
  }
}

/** The notice after `fact`, and what the page does to match it. */
export function stepNotice(
  notice: CaptionNotice,
  fact: CaptionFact,
  view: SourceView,
): { readonly notice: CaptionNotice; readonly action: NoticeAction } {
  const next = nextNotice(notice, noticeFactOf(fact, view));
  if (next.kind === "shown" && (notice.kind !== "shown" || notice.reason !== next.reason)) {
    return { notice: next, action: { kind: "show", reason: next.reason } };
  }
  if (notice.kind === "shown" && next.kind !== "shown") {
    return { notice: next, action: { kind: "remove" } };
  }
  return { notice: next, action: { kind: "keep" } };
}
