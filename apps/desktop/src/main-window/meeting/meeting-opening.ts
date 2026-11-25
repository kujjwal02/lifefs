// Where the meeting page goes when it opens, and when a citation names a line.
import { useCallback, useEffect, useRef, useState } from "react";
import type { WholeTranscript } from "../client/queries";
import { type MeetingAt, useNavigation } from "../view";
import type { CiteTarget } from "./cite-target";
import { type ShownClock, wholeCallView } from "./meeting-clocks";
import type { MeetingTab } from "./meeting-tabs";
import type { Playback } from "./playback";
import type { PlayerMedia } from "./player-media";
import { createSegmentFocus, type SegmentFocus } from "./segment-focus";

/** Where `at` is on the recording: known, still unknown until the transcript is read, or gone. */
function positionOf(at: MeetingAt, transcript: WholeTranscript): number | "unknown" | "gone" {
  switch (at.kind) {
    case "position":
      return at.atMs;
    case "line":
      switch (transcript.status) {
        case "loading":
        case "reading":
          return "unknown";
        case "failed":
          return "gone";
        case "complete":
          return transcript.lines.find((line) => line.seq === at.seq)?.start_ms ?? "gone";
      }
  }
}

/**
 * Moves the player to where each opening asks. The first opening cues it, so the page does not
 * start playing on its own; a later one (a citation or link for the meeting on screen) seeks
 * and plays. An opening at a line also shows that line. A line that has left the transcript
 * leaves the player where it is. Until the player knows its file, it does not know which clock
 * `at` is on, so the opening waits.
 */
export function useOpening(
  playback: Playback,
  at: MeetingAt,
  transcript: WholeTranscript,
  player: PlayerMedia,
  showLine: (seq: number) => void,
) {
  const served = useRef<MeetingAt | "none_yet">("none_yet");
  // A failed media read can still turn out to be a stem after Retry.
  const isFileKnown = player.kind !== "loading" && player.kind !== "failed";
  useEffect(() => {
    if (!isFileKnown || served.current === at) return;
    const positionMs = positionOf(at, transcript);
    if (positionMs === "unknown") return;
    const wasFirst = served.current === "none_yet";
    served.current = at;
    if (positionMs === "gone") return;
    if (at.kind === "line") showLine(at.seq);
    if (wasFirst) playback.cue(positionMs);
    else playback.seek(positionMs);
  }, [playback, at, transcript, isFileKnown, showLine]);
}

/**
 * A citation opens the Transcript at its segment, shows it, and plays from there. A stem plays
 * on its own clock, so a citation there opens the whole call at the line, which then shows the
 * line and plays from it the same way.
 */
export function useCite(
  shownClock: ShownClock,
  showTab: (tab: MeetingTab) => void,
  seekLine: (positionMs: number) => void,
): {
  readonly focus: SegmentFocus;
  readonly showLine: (seq: number) => void;
  readonly onCite: (cite: CiteTarget) => void;
} {
  const [focus] = useState(createSegmentFocus);
  const { show } = useNavigation();
  const showLine = useCallback(
    (seq: number) => {
      showTab("transcript");
      focus.show(seq);
    },
    [showTab, focus],
  );
  const onCite = useCallback(
    (cite: CiteTarget) => {
      switch (shownClock.kind) {
        case "call":
          showLine(cite.seq);
          seekLine(cite.startMs);
          return;
        case "stem":
          show(wholeCallView(shownClock.folderName, { kind: "line", seq: cite.seq }));
          return;
      }
    },
    [shownClock, showLine, seekLine, show],
  );
  return { focus, showLine, onCite };
}
