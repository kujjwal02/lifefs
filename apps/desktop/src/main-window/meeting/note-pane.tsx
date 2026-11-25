import { AsyncView, Skeleton } from "@lifefs/ui";
import { useMemo } from "react";
import { filledState } from "../../server/queries";
import { useMeetingNotes } from "../client/note-queries";
import { useWholeTranscript } from "../client/queries";
import type { TranscriptLine } from "../client/schema";
import { type CallLines, CallLinesProvider } from "./citation-chip";
import type { CiteTarget } from "./cite-target";
import { GeneratedNotes } from "./note-states";
import { OwnerNotes } from "./owner-notes";
import { speakerColours } from "./speaker-colours";

const noLines: readonly TranscriptLine[] = [];

/**
 * The call's lines for chips and owner colours. The page already reads the transcript, so this
 * reuses its cache; until it loads, chips show their quote alone and owners are neutral.
 */
function useCallLinesOf(meetingId: string, onCite: (cite: CiteTarget) => void): CallLines {
  const transcript = useWholeTranscript(meetingId);
  const lines =
    transcript.status === "reading" || transcript.status === "complete"
      ? transcript.lines
      : noLines;
  const read = useMemo(() => {
    const bySeq = new Map(lines.map((line) => [line.seq, line]));
    return { lineOf: (seq: number) => bySeq.get(seq), colours: speakerColours(lines) };
  }, [lines]);
  return useMemo(() => ({ ...read, onCite }), [read, onCite]);
}

function NotesLoading() {
  return (
    <div className="flex max-w-note flex-col gap-2.5">
      <Skeleton className="h-3 w-40" />
      <Skeleton className="h-4 w-full" />
      <Skeleton className="h-4 w-2/3" />
    </div>
  );
}

/**
 * The meeting's notes: what the summary step wrote, as typed sections with citations, then the
 * owner's own notes. A citation's press hands its line to `onCite`.
 */
export function NotePane({
  meetingId,
  onCite,
}: {
  readonly meetingId: string;
  readonly onCite: (cite: CiteTarget) => void;
}) {
  const notes = useMeetingNotes(meetingId);
  const callLines = useCallLinesOf(meetingId, onCite);
  return (
    <CallLinesProvider value={callLines}>
      <div className="pb-6">
        <AsyncView
          state={filledState(notes)}
          loadingLabel="Reading the notes"
          loading={<NotesLoading />}
        >
          {(view) => <GeneratedNotes state={view.state} />}
        </AsyncView>
        <OwnerNotes meetingId={meetingId} />
      </div>
    </CallLinesProvider>
  );
}
