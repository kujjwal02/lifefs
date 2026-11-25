import { type AsyncState, AsyncView, cn } from "@lifefs/ui";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlayedMedia } from "../../gen/bindings";
import { asyncState } from "../../server/queries";
import {
  useCallMedia,
  useExportNote,
  useImportedRecording,
  useMeeting,
  useMeetingForCall,
  useWholeTranscript,
  type WholeTranscript,
} from "../client/queries";
import { importedStateOf, type MeetingDetail } from "../client/schema";
import { type AppCommand, useCommands } from "../commands";
import { atPosition, type MeetingAt, useNavigation } from "../view";
import type { CiteTarget } from "./cite-target";
import { MeetingHeader, type NowPlayingVisibility } from "./meeting-header";
import { type MeetingTab, MeetingTabs, meetingTabs } from "./meeting-tabs";
import { edgeScrollClass, pageInsetClass } from "./page-inset";
import { createPlayback, type Playback, type Run, useRun } from "./playback";
import { type PlayerMedia, playerMediaOf } from "./player-media";
import { createSegmentFocus } from "./segment-focus";

function useMeetingCommands(showTab: (tab: MeetingTab) => void, exportNote: () => void) {
  const commands = useMemo(
    (): AppCommand[] => [
      {
        id: "meeting.export",
        title: "Export note as markdown",
        group: "meeting",
        keywords: ["save", "file"],
        commandKey: "e",
        run: exportNote,
      },
      ...meetingTabs.map(
        (tab): AppCommand => ({
          id: `meeting.show_${tab.value}`,
          title: `Show ${tab.label.toLowerCase()}`,
          group: "meeting",
          keywords: ["tab"],
          commandKey: null,
          run: () => {
            showTab(tab.value);
          },
        }),
      ),
    ],
    [showTab, exportNote],
  );
  useCommands(commands);
}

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
 * and plays. A line that has left the transcript leaves the player where it is. Until the
 * player knows its file, it does not know which clock `at` is on, so the opening waits.
 */
function useOpening(
  playback: Playback,
  at: MeetingAt,
  transcript: WholeTranscript,
  player: PlayerMedia,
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
    if (wasFirst) playback.cue(positionMs);
    else playback.seek(positionMs);
  }, [playback, at, transcript, isFileKnown]);
}

/** A meeting page plays the whole call unless a media link named one file. */
const wholeCall: PlayedMedia = { file: "folder" };

/**
 * The page's two clocks. The transcript follows the call's clock. A stem is one segment on its
 * own clock, so its element gets a playback the transcript does not read, and while it plays the
 * transcript reads a clock that stands still, so it marks no line.
 */
function useClocks(player: PlayerMedia) {
  const [callPlayback] = useState(() => createPlayback(0));
  const [stemPlayback] = useState(() => createPlayback(0));
  const [stillClock] = useState(() => createPlayback(-1));
  const { show } = useNavigation();
  const stemFolder =
    player.kind === "playable" && player.clock.kind === "stem" ? player.folderName : null;
  // A transcript line is on the call's clock, so while a stem plays it opens the whole call there.
  const seekLine = useCallback(
    (positionMs: number) => {
      if (stemFolder === null) {
        callPlayback.seek(positionMs);
        return;
      }
      show({ view: "call", folderName: stemFolder, media: wholeCall, at: atPosition(positionMs) });
    },
    [stemFolder, callPlayback, show],
  );
  const playWholeCall = useCallback(
    (folderName: string) => {
      show({ view: "call", folderName, media: wholeCall, at: atPosition(0) });
    },
    [show],
  );
  return {
    playerPlayback: stemFolder === null ? callPlayback : stemPlayback,
    transcriptPlayback: stemFolder === null ? callPlayback : stillClock,
    seekLine,
    playWholeCall,
  };
}

/**
 * The header's pill stands in for the player while it is out of sight: media under way and a
 * tab other than Transcript open.
 */
function nowPlayingOf(run: Run, tab: MeetingTab): NowPlayingVisibility {
  switch (run) {
    case "idle":
      return "hidden";
    case "playing":
    case "paused":
      return tab === "transcript" ? "hidden" : "shown";
  }
}

/** A citation opens the Transcript at its segment, shows it, and plays from there. */
function useCite(showTab: (tab: MeetingTab) => void, seekLine: (positionMs: number) => void) {
  const [focus] = useState(createSegmentFocus);
  const onCite = useCallback(
    (cite: CiteTarget) => {
      showTab("transcript");
      focus.show(cite.seq);
      seekLine(cite.startMs);
    },
    [showTab, focus, seekLine],
  );
  return { focus, onCite };
}

function MeetingPage({
  meeting,
  at,
  played,
}: {
  readonly meeting: MeetingDetail;
  readonly at: MeetingAt;
  readonly played: PlayedMedia;
}) {
  const transcript = useWholeTranscript(meeting.id);
  const callMedia = useCallMedia(meeting.call_id);
  const imported = useImportedRecording(
    importedStateOf(meeting.media) === null ? null : meeting.id,
  );
  const player = playerMediaOf(meeting, { callMedia, imported }, played);
  const { playerPlayback, transcriptPlayback, seekLine, playWholeCall } = useClocks(player);
  useOpening(playerPlayback, at, transcript, player);
  const [tab, setTab] = useState<MeetingTab>("transcript");
  const exported = useExportNote();
  const { mutate: startExport } = exported;
  const exportNote = useCallback(() => {
    startExport(meeting.id);
  }, [startExport, meeting.id]);
  useMeetingCommands(setTab, exportNote);
  const { focus, onCite } = useCite(setTab, seekLine);
  const run = useRun(playerPlayback);
  // A pill or tab change rerenders the page; the transcript pane need not follow.
  const transcriptPlayer = useMemo(
    () => ({
      media: player,
      playerPlayback,
      transcriptPlayback,
      seekLine,
      onPlayWholeCall: playWholeCall,
      focus,
    }),
    [player, playerPlayback, transcriptPlayback, seekLine, playWholeCall, focus],
  );
  return (
    // A window too short for the tabs' minimum scrolls the whole page.
    <div className={cn("flex h-full flex-col gap-3 overflow-y-auto", edgeScrollClass)}>
      <MeetingHeader
        meeting={meeting}
        exported={exported}
        onExport={exportNote}
        playback={playerPlayback}
        nowPlaying={nowPlayingOf(run, tab)}
        onOpenTranscript={() => {
          setTab("transcript");
        }}
      />
      <MeetingTabs
        tab={tab}
        onTab={setTab}
        meetingId={meeting.id}
        transcript={transcript}
        player={transcriptPlayer}
        onCite={onCite}
      />
    </div>
  );
}

/** Insets every state of the meeting, loading and failure included, from the window's edge. */
function MeetingView({
  meeting,
  loadingLabel,
  at,
  played,
}: {
  /** A meeting the server did not find is null, and shows as empty. */
  readonly meeting: AsyncState<MeetingDetail | null>;
  readonly loadingLabel: string;
  readonly at: MeetingAt;
  readonly played: PlayedMedia;
}) {
  return (
    <div className={cn("h-full pt-5", pageInsetClass)}>
      <AsyncView
        state={meeting}
        loadingLabel={loadingLabel}
        empty={{
          title: "Meeting not found",
          children: "It may have been deleted. Pick another from Meetings.",
        }}
      >
        {(opened) =>
          opened === null ? null : <MeetingPage meeting={opened} at={at} played={played} />
        }
      </AsyncView>
    </div>
  );
}

/** A meeting: the player, and the transcript, note and speakers under it. */
export function MeetingScreen({
  meetingId,
  at,
}: {
  readonly meetingId: string;
  readonly at: MeetingAt;
}) {
  const meeting = useMeeting(meetingId);
  return (
    <MeetingView
      meeting={asyncState(meeting, (opened) => opened === null)}
      loadingLabel="Opening the meeting"
      at={at}
      played={wholeCall}
    />
  );
}

/** The meeting of a call folder, for a `lifefs://` or `meetingcapture://` link. */
export function CallScreen({
  folderName,
  media,
  at,
}: {
  readonly folderName: string;
  readonly media: PlayedMedia;
  readonly at: MeetingAt;
}) {
  const meeting = useMeetingForCall(folderName);
  return (
    <MeetingView
      meeting={asyncState(meeting, (opened) => opened === null)}
      loadingLabel="Finding the call's meeting"
      at={at}
      played={media}
    />
  );
}
