import { Tabs } from "@lifefs/ui";
import { type ReactNode, useRef } from "react";
import type { WholeTranscript } from "../client/queries";
import { NotePane } from "./note-pane";
import { edgePanelClass } from "./page-inset";
import type { Playback } from "./playback";
import { SpeakersPanel } from "./speakers-panel";
import { Transcript } from "./transcript";

export type MeetingTab = "transcript" | "note" | "speakers";

export const meetingTabs = [
  { value: "transcript", label: "Transcript" },
  { value: "note", label: "Note" },
  { value: "speakers", label: "Speakers" },
] as const satisfies readonly { value: MeetingTab; label: string }[];

/** The tab list and a scroll box per tab, which runs to the window's edge. */
export function MeetingTabs({
  tab,
  onTab,
  meetingId,
  transcript,
  playback,
  seekLine,
}: {
  readonly tab: MeetingTab;
  readonly onTab: (tab: MeetingTab) => void;
  readonly meetingId: string;
  readonly transcript: WholeTranscript;
  readonly playback: Playback;
  readonly seekLine: (positionMs: number) => void;
}): ReactNode {
  const transcriptScroller = useRef<HTMLDivElement | null>(null);
  return (
    <Tabs
      label="Meeting part"
      value={tab}
      options={meetingTabs}
      onValueChange={onTab}
      // Below this the page scrolls as a whole, so a tall header never squeezes the tab to nothing.
      className="min-h-60 flex-1"
      panelClassName={edgePanelClass}
      panelRefs={{ transcript: transcriptScroller }}
      panels={{
        transcript: (
          <Transcript
            transcript={transcript}
            playback={playback}
            seekLine={seekLine}
            scroller={transcriptScroller}
          />
        ),
        note: (
          <NotePane
            meetingId={meetingId}
            onCite={() => {
              onTab("transcript");
            }}
          />
        ),
        speakers: <SpeakersPanel meetingId={meetingId} />,
      }}
    />
  );
}
