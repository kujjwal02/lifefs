import { AsyncView, Button, Confirm, Segmented } from "@lifefs/ui";
import { IconArrowLeft, IconFileExport, IconTrash } from "@tabler/icons-react";
import { useMemo, useState } from "react";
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

function useMeetingCommands(meetingId: string, showTab: (tab: MeetingTab) => void, exportNote: () => void) {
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
        <Button
          size="sm"
          variant="ghost"
          className="bg-tint"
          onClick={() => {
            setIsConfirming(true);
          }}
        >
          <IconTrash aria-hidden />
          Delete
        </Button>
      </div>
      <h1 className="text-heading font-semibold tracking-[-0.01em]">{meeting.title}</h1>
      <p className="text-caption text-muted">
        {istStamp(meeting.started_at)} IST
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

function MeetingPage({ meeting, atMs }: { readonly meeting: MeetingDetail; readonly atMs: number }) {
  const [playback] = useState(() => createPlayback(atMs));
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
  atMs,
}: {
  readonly meetingId: string;
  readonly atMs: number;
}) {
  const meeting = useMeeting(meetingId);
  return (
    <AsyncView
      state={asyncState(meeting, () => false)}
      loadingLabel="Opening the meeting"
      empty={emptyMeeting}
    >
      {(opened) => <MeetingPage meeting={opened} atMs={atMs} />}
    </AsyncView>
  );
}

/** The meeting of a call folder, for a `lifefs://` or `meetingcapture://` link. */
export function CallScreen({
  folderName,
  atMs,
}: {
  readonly folderName: string;
  readonly atMs: number;
}) {
  const meeting = useMeetingForCall(folderName);
  return (
    <AsyncView
      state={asyncState(meeting, () => false)}
      loadingLabel="Finding the call's meeting"
      empty={emptyMeeting}
    >
      {(opened) => <MeetingPage meeting={opened} atMs={atMs} />}
    </AsyncView>
  );
}
