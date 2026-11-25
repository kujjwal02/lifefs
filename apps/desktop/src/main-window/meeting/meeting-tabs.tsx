import { cn, Tabs } from "@lifefs/ui";
import { type ReactNode, useRef } from "react";
import type { WholeTranscript } from "../client/queries";
import type { CiteTarget } from "./cite-target";
import { NotePane } from "./note-pane";
import { edgePanelClass, edgeScrollClass } from "./page-inset";
import type { Playback } from "./playback";
import { Player } from "./player";
import type { PlayerMedia } from "./player-media";
import type { SegmentFocus } from "./segment-focus";
import { SpeakersPanel } from "./speakers-panel";
import { Transcript } from "./transcript";

export type MeetingTab = "transcript" | "note" | "speakers";

export const meetingTabs = [
  { value: "transcript", label: "Transcript" },
  { value: "note", label: "Note" },
  { value: "speakers", label: "Speakers" },
] as const satisfies readonly { value: MeetingTab; label: string }[];

/** What the Transcript tab plays and how its lines move the player. */
export interface TranscriptPlayer {
  readonly media: PlayerMedia;
  /** The clock of the file shown: the call's, or a stem's own. */
  readonly playerPlayback: Playback;
  /** The call's clock, which marks the current segment. */
  readonly transcriptPlayback: Playback;
  readonly seekLine: (positionMs: number) => void;
  readonly onPlayWholeCall: (folderName: string) => void;
  readonly focus: SegmentFocus;
}

/**
 * The player pinned above the transcript, which scrolls on its own under it. The transcript's
 * scroll box runs to the window's edge, so its scrollbar sits there.
 */
function TranscriptPane({
  transcript,
  player,
}: {
  readonly transcript: WholeTranscript;
  readonly player: TranscriptPlayer;
}) {
  const scroller = useRef<HTMLDivElement | null>(null);
  return (
    <div className="flex h-full flex-col">
      <div className="shrink-0 pb-3">
        <Player
          media={player.media}
          playback={player.playerPlayback}
          onPlayWholeCall={player.onPlayWholeCall}
        />
      </div>
      <div ref={scroller} className={cn("min-h-0 flex-1 overflow-y-auto", edgeScrollClass)}>
        <Transcript
          transcript={transcript}
          playback={player.transcriptPlayback}
          seekLine={player.seekLine}
          scroller={scroller}
          focus={player.focus}
        />
      </div>
    </div>
  );
}

/**
 * The tab list and a box per tab, which runs to the window's edge. Every panel stays mounted, so
 * the player in the Transcript tab keeps playing while another tab is open.
 */
export function MeetingTabs({
  tab,
  onTab,
  meetingId,
  transcript,
  player,
  onCite,
}: {
  readonly tab: MeetingTab;
  readonly onTab: (tab: MeetingTab) => void;
  readonly meetingId: string;
  readonly transcript: WholeTranscript;
  readonly player: TranscriptPlayer;
  readonly onCite: (cite: CiteTarget) => void;
}): ReactNode {
  return (
    <Tabs
      label="Meeting part"
      value={tab}
      options={meetingTabs}
      onValueChange={onTab}
      // Below this the page scrolls as a whole, so a tall header never squeezes the tab to nothing.
      className="min-h-60 flex-1"
      panelClassName={edgePanelClass}
      panels={{
        transcript: <TranscriptPane transcript={transcript} player={player} />,
        note: <NotePane meetingId={meetingId} transcript={transcript} onCite={onCite} />,
        speakers: <SpeakersPanel meetingId={meetingId} />,
      }}
    />
  );
}
