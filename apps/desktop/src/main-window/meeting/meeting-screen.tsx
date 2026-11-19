import { AsyncView, Button, Confirm, Segmented } from "@lifefs/ui";
import { IconArrowLeft, IconFileExport, IconTrash } from "@tabler/icons-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { istStamp } from "../../format";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import {
  useCallMedia,
  useDeleteMeeting,
  useExportNote,
  useMeeting,
  useMeetingForCall,
} from "../client/queries";
import type { MeetingDetail } from "../client/schema";
import { type AppCommand, useCommands } from "../commands";
import { useNavigation } from "../view";
import { NotePane } from "./note-pane";
import { createPlayback, type Playback } from "./playback";
import { Player } from "./player";
import { SpeakersPanel } from "./speakers-panel";
import { Transcript } from "./transcript";

type MeetingTab = "transcript" | "note" | "speakers";

const tabs = [
  { value: "transcript", label: "Transcript" },
  { value: "note", label: "Note" },
  { value: "speakers", label: "Speakers" },
] as const satisfies readonly { value: MeetingTab; label: string }[];

function TabBody({
  tab,
  meetingId,
  playback,
}: {
  readonly tab: MeetingTab;
  readonly meetingId: string;
  readonly playback: Playback;
}) {
  switch (tab) {
    case "transcript":
      return <Transcript meetingId={meetingId} playback={playback} />;
    case "note":
      return <NotePane meetingId={meetingId} />;
    case "speakers":
      return <SpeakersPanel meetingId={meetingId} />;
  }
}

function useMeetingCommands(
  meetingId: string,
  showTab: (tab: MeetingTab) => void,
  exportNote: () => void,
) {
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
      ...tabs.map(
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
    // The meeting id keeps the commands of two meetings apart when the page changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- showTab and exportNote are stable
    [meetingId],
  );
  useCommands(commands);
}

function HeaderActions({
  onExport,
  onDelete,
}: {
  readonly onExport: () => void;
  readonly onDelete: () => void;
}) {
  const navigation = useNavigation();
  return (
    <div className="flex items-start gap-2">
      <Button
        size="sm"
        variant="ghost"
        onClick={() => {
          navigation.show({ view: "meetings" });
        }}
      >
        <IconArrowLeft aria-hidden />
        Meetings
      </Button>
      <div className="flex-1" />
      <Button size="sm" variant="ghost" className="bg-tint" onClick={onExport}>
        <IconFileExport aria-hidden />
        Export note
      </Button>
      <Button size="sm" variant="ghost" className="bg-tint" onClick={onDelete}>
        <IconTrash aria-hidden />
        Delete
      </Button>
    </div>
  );
}

function Header({
  meeting,
  onExport,
  exportStatus,
}: {
  readonly meeting: MeetingDetail;
  readonly onExport: () => void;
  readonly exportStatus: string | null;
}) {
  const navigation = useNavigation();
  const remove = useDeleteMeeting();
  const [isConfirming, setIsConfirming] = useState(false);
  return (
    <header className="flex flex-col gap-1">
      <HeaderActions
        onExport={onExport}
        onDelete={() => {
          setIsConfirming(true);
        }}
      />
      <h1 className="text-heading font-semibold tracking-[-0.01em]">{meeting.title}</h1>
      <p className="text-caption text-muted">
        {istStamp(meeting.started_at)}
        {meeting.attendees.length === 0 ? "" : ` · ${meeting.attendees.join(", ")}`}
      </p>
      {exportStatus === null ? null : <p className="text-caption text-muted">{exportStatus}</p>}
      {remove.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(remove.error)}
        </p>
      ) : null}
      <Confirm
        open={isConfirming}
        onOpenChange={setIsConfirming}
        title="Delete this meeting?"
        description="Its transcript and note are removed from lifefs. Recording files on this Mac stay."
        action="Delete"
        tone="danger"
        onConfirm={() => {
          remove.mutate(meeting.id, {
            onSuccess: () => {
              navigation.show({ view: "meetings" });
            },
          });
        }}
      />
    </header>
  );
}

/** One request to open the meeting at a time. Each navigation makes a new object. */
interface Opening {
  readonly atMs: number;
}

/** Seeks when a citation or a link opens the meeting that is already on screen. */
function useSeekOnReopen(playback: Playback, opening: Opening) {
  const served = useRef(opening);
  useEffect(() => {
    // The first opening is the playback's start position; the same line can be opened twice.
    if (served.current === opening) return;
    served.current = opening;
    playback.seek(opening.atMs);
  }, [playback, opening]);
}

function MeetingPage({
  meeting,
  opening,
}: {
  readonly meeting: MeetingDetail;
  readonly opening: Opening;
}) {
  const [playback] = useState(() => createPlayback(opening.atMs));
  useSeekOnReopen(playback, opening);
  const [tab, setTab] = useState<MeetingTab>("transcript");
  const media = useCallMedia(meeting.call_id);
  const exported = useExportNote();
  const exportNote = () => {
    exported.mutate(meeting.id);
  };
  useMeetingCommands(meeting.id, setTab, exportNote);
  const exportStatus = exported.isSuccess
    ? `Exported to ${exported.data.path}`
    : exported.isError
      ? failureMessage(exported.error)
      : null;
  return (
    <div className="flex h-full min-h-0 flex-col gap-3 px-6 pt-5">
      <Header meeting={meeting} onExport={exportNote} exportStatus={exportStatus} />
      <Player meeting={meeting} media={media.data ?? null} playback={playback} />
      <Segmented label="Meeting part" value={tab} options={tabs} onValueChange={setTab} />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <TabBody tab={tab} meetingId={meeting.id} playback={playback} />
      </div>
    </div>
  );
}

const emptyMeeting = {
  title: "Meeting not found",
  children: "It may have been deleted. Pick another from Meetings.",
};

/** A meeting: the player, and the transcript, note and speakers under it. */
export function MeetingScreen({
  meetingId,
  opening,
}: {
  readonly meetingId: string;
  readonly opening: Opening;
}) {
  const meeting = useMeeting(meetingId);
  return (
    <AsyncView
      state={asyncState(meeting, (opened) => opened === null)}
      loadingLabel="Opening the meeting"
      empty={emptyMeeting}
    >
      {(opened) => (opened === null ? null : <MeetingPage meeting={opened} opening={opening} />)}
    </AsyncView>
  );
}

/** The meeting of a call folder, for a `lifefs://` or `meetingcapture://` link. */
export function CallScreen({
  folderName,
  opening,
}: {
  readonly folderName: string;
  readonly opening: Opening;
}) {
  const meeting = useMeetingForCall(folderName);
  return (
    <AsyncView
      state={asyncState(meeting, (opened) => opened === null)}
      loadingLabel="Finding the call's meeting"
      empty={emptyMeeting}
    >
      {(opened) => (opened === null ? null : <MeetingPage meeting={opened} opening={opening} />)}
    </AsyncView>
  );
}
