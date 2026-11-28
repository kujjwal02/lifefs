import { type AsyncState, AsyncView, cn } from "@lifefs/ui";
import { useCallback, useMemo, useState } from "react";
import type { PlayedMedia } from "../../gen/bindings";
import { asyncState } from "../../server/queries";
import {
  useCallMedia,
  useExportNote,
  useImportedRecording,
  useMeeting,
  useMeetingForCall,
  useWholeTranscript,
} from "../client/queries";
import { importedStateOf, type MeetingDetail } from "../client/schema";
import { type AppCommand, useCommands } from "../commands";
import type { MeetingAt } from "../view";
import { CallJobStatus } from "./call-job-status";
import { useClocks } from "./meeting-clocks";
import { MeetingHeader, type NowPlayingVisibility } from "./meeting-header";
import { useCite, useOpening } from "./meeting-opening";
import { type MeetingTab, MeetingTabs, meetingTabs } from "./meeting-tabs";
import { edgeScrollClass, pageInsetClass } from "./page-inset";
import { wholeCall } from "./played-file";
import { type Run, useRun } from "./playback";
import { playerMediaOf } from "./player-media";
import { useShownTimes } from "../../shell/shown-zone";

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

function MeetingPage({
  meeting,
  at,
  played,
}: {
  readonly meeting: MeetingDetail;
  readonly at: MeetingAt;
  readonly played: PlayedMedia;
}) {
  const times = useShownTimes();
  const transcript = useWholeTranscript(meeting.id);
  const callMedia = useCallMedia(meeting.call_id);
  const imported = useImportedRecording(
    importedStateOf(meeting.media) === null ? null : meeting.id,
  );
  const player = playerMediaOf(meeting, { callMedia, imported }, played, times);
  const { shownClock, playerPlayback, transcriptPlayback, seekLine, playWholeCall } =
    useClocks(player);
  const [tab, setTab] = useState<MeetingTab>("transcript");
  const { focus, showLine, onCite } = useCite(shownClock, setTab, seekLine);
  useOpening(playerPlayback, at, transcript, player, showLine);
  const exported = useExportNote();
  const { mutate: startExport } = exported;
  const exportNote = useCallback(() => {
    startExport(meeting.id);
  }, [startExport, meeting.id]);
  useMeetingCommands(setTab, exportNote);
  const run = useRun(playerPlayback);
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
      <CallJobStatus folderName={meeting.call_folder} />
      <MeetingTabs
        tab={tab}
        onTab={setTab}
        meetingId={meeting.id}
        transcript={transcript}
        player={{
          media: player,
          playerPlayback,
          transcriptPlayback,
          seekLine,
          onPlayWholeCall: playWholeCall,
          focus,
        }}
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
