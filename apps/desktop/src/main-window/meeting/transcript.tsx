import { AsyncView, Button, cn } from "@lifefs/ui";
import { useEffect, useMemo, useRef } from "react";
import { failureMessage } from "../../server/api";
import { useTranscript } from "../client/queries";
import type { TranscriptLine } from "../client/schema";
import { type Playback, useCurrentLineIndex } from "./playback";

/** After the owner scrolls, the transcript stops following the player for this long. */
const FOLLOW_PAUSE_MS = 3_000;

const speakerClasses = [
  "text-speaker-1",
  "text-speaker-2",
  "text-speaker-3",
  "text-speaker-4",
  "text-speaker-5",
  "text-speaker-6",
] as const;

function speakerLabel(line: TranscriptLine): string {
  if (line.speaker_name !== null) return line.speaker_name;
  return line.speaker === null ? "Unknown speaker" : `Speaker ${String(line.speaker + 1)}`;
}

function speakerClass(line: TranscriptLine): string {
  if (line.speaker === null) return "text-muted";
  return speakerClasses[line.speaker % speakerClasses.length] ?? "text-muted";
}

/** A position as m:ss, or h:mm:ss past an hour. */
export function clockOf(positionMs: number): string {
  const totalSeconds = Math.floor(positionMs / 1000);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return hours === 0
    ? `${String(minutes)}:${seconds}`
    : `${String(hours)}:${String(minutes).padStart(2, "0")}:${seconds}`;
}

function LineRow({
  line,
  previous,
  isCurrent,
  onSeek,
}: {
  readonly line: TranscriptLine;
  readonly previous: TranscriptLine | undefined;
  readonly isCurrent: boolean;
  readonly onSeek: () => void;
}) {
  const startsTurn = previous === undefined || previous.speaker !== line.speaker;
  return (
    <li>
      {startsTurn ? (
        <p className={cn("mt-3 px-2 text-caption font-semibold", speakerClass(line))}>
          {speakerLabel(line)}
        </p>
      ) : null}
      <button
        type="button"
        data-seq={line.seq}
        aria-current={isCurrent ? "true" : undefined}
        onClick={onSeek}
        className={cn(
          "flex w-full gap-3 rounded-sm px-2 py-1 text-left transition-colors duration-(--duration-press) hover:bg-tint-strong",
          isCurrent && "bg-accent-soft hover:bg-accent-soft",
        )}
      >
        <span className="w-12 shrink-0 pt-px font-mono text-caption text-muted">
          {clockOf(line.start_ms)}
        </span>
        <span className="min-w-0 flex-1 cursor-text select-text">{line.text}</span>
      </button>
    </li>
  );
}

function Lines({
  lines,
  playback,
}: {
  readonly lines: readonly TranscriptLine[];
  readonly playback: Playback;
}) {
  const startsMs = useMemo(() => lines.map((line) => line.start_ms), [lines]);
  const currentIndex = useCurrentLineIndex(playback, startsMs);
  const list = useRef<HTMLOListElement | null>(null);
  const lastScrolledAtMs = useRef(0);
  const currentSeq = lines[currentIndex]?.seq;
  useEffect(() => {
    if (currentSeq === undefined) return;
    if (Date.now() - lastScrolledAtMs.current < FOLLOW_PAUSE_MS) return;
    list.current
      ?.querySelector(`[data-seq="${String(currentSeq)}"]`)
      ?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [currentSeq]);
  return (
    <ol
      ref={list}
      onWheel={() => {
        lastScrolledAtMs.current = Date.now();
      }}
      className="flex flex-col pb-6"
    >
      {lines.map((line, index) => (
        <LineRow
          key={line.seq}
          line={line}
          previous={lines[index - 1]}
          isCurrent={index === currentIndex}
          onSeek={() => {
            playback.seek(line.start_ms);
          }}
        />
      ))}
    </ol>
  );
}

/** The transcript. The current line follows the player; a click on a line seeks the player. */
export function Transcript({
  meetingId,
  playback,
}: {
  readonly meetingId: string;
  readonly playback: Playback;
}) {
  const transcript = useTranscript(meetingId);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = transcript;
  useEffect(() => {
    // The synced scroll and a citation's line need the whole transcript, so read every page.
    if (hasNextPage && !isFetchingNextPage) void fetchNextPage();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);
  const lines = useMemo(
    () => transcript.data?.pages.flatMap((page) => page.lines) ?? [],
    [transcript.data],
  );
  if (transcript.status === "error") {
    return (
      <div className="flex items-center gap-3 py-3">
        <p role="alert" className="text-danger">
          {failureMessage(transcript.error)}
        </p>
        <Button size="sm" variant="ghost" onClick={() => void transcript.refetch()}>
          Try again
        </Button>
      </div>
    );
  }
  return (
    <AsyncView
      state={
        transcript.status === "pending"
          ? { status: "loading" }
          : lines.length === 0
            ? { status: "empty" }
            : { status: "ready", value: lines }
      }
      loadingLabel="Reading the transcript"
      empty={{
        title: "No transcript yet",
        children: "It appears here when the call is transcribed.",
      }}
    >
      {(shown) => <Lines lines={shown} playback={playback} />}
    </AsyncView>
  );
}
