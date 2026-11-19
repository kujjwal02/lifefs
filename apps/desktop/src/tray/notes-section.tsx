import { Badge, cn, layoutTransition } from "@lifefs/ui";
import { useMutation } from "@tanstack/react-query";
import { motion } from "motion/react";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { RECENT_NOTE_LIMIT, useRecentNotes, useRetryJob } from "../server/queries";
import type { RecentNote } from "../server/schema";
import { TrayQuiet, TrayReadError, TraySection, TraySkeleton } from "./parts";

function RetryButton({
  jobId,
  title,
  noteTitle,
}: {
  readonly jobId: string;
  readonly title: string;
  readonly noteTitle: string;
}) {
  const retry = useRetryJob();
  return (
    <button
      type="button"
      disabled={retry.isPending}
      aria-label={retry.isPending ? `Retrying ${noteTitle}` : `Retry ${noteTitle}`}
      title={retry.isError ? failureMessage(retry.error) : title}
      onClick={() => {
        retry.mutate(jobId);
      }}
      className="min-h-6 min-w-6 rounded-sm px-1.5 text-caption font-medium text-accent hover:bg-accent-soft disabled:opacity-50"
    >
      {retry.isPending ? "Retrying…" : "Retry"}
    </button>
  );
}

function NoteStatus({ note }: { readonly note: RecentNote }) {
  switch (note.note.state) {
    case "ready":
      return <Badge tone="success">Note ready</Badge>;
    case "writing":
      return <Badge tone="working">Writing note</Badge>;
    case "too_short":
      return <span className="text-caption text-muted">Too short for a note</span>;
    case "summary_failed":
      return (
        <span className="flex items-center gap-1">
          <Badge tone="danger">Summary failed</Badge>
          <RetryButton
            jobId={note.note.job_id}
            title="Write the summary again"
            noteTitle={note.title}
          />
        </span>
      );
    case "note_failed":
      return (
        <span className="flex items-center gap-1">
          <Badge tone="danger">Note failed</Badge>
          <span aria-hidden="true" className="text-caption text-muted">
            ·
          </span>
          <RetryButton
            jobId={note.note.job_id}
            title="Run the failed step again"
            noteTitle={note.title}
          />
        </span>
      );
    case "cancelled":
      return (
        <span className="flex items-center gap-1">
          <Badge tone="neutral">Cancelled</Badge>
          <span aria-hidden="true" className="text-caption text-muted">
            ·
          </span>
          <RetryButton
            jobId={note.note.job_id}
            title="Write the note after all"
            noteTitle={note.title}
          />
        </span>
      );
  }
}

function notePath(note: RecentNote): string | null {
  switch (note.note.state) {
    case "ready":
    case "summary_failed":
      return note.note.path;
    case "writing":
    case "too_short":
    case "note_failed":
    case "cancelled":
      return null;
  }
}

function NoteRow({ note, isFocused }: { readonly note: RecentNote; readonly isFocused: boolean }) {
  const path = notePath(note);
  const open = useMutation({ mutationFn: (notePath: string) => commands.openNote(notePath) });
  const name = <span className="min-w-0 flex-1 truncate text-left">{note.title}</span>;
  return (
    <motion.li
      layout="position"
      transition={layoutTransition}
      className={cn(
        "-mx-1.5 flex flex-col rounded-sm px-1.5 transition-colors duration-(--duration-change)",
        isFocused && "bg-accent-soft",
      )}
    >
      <div className="flex min-h-8 items-center justify-between gap-3">
        {path === null ? (
          name
        ) : (
          <button
            type="button"
            title="Open the note"
            onClick={() => {
              open.mutate(path);
            }}
            className="flex min-h-8 min-w-0 flex-1 items-center rounded-xs hover:underline"
          >
            {name}
          </button>
        )}
        <NoteStatus note={note} />
      </div>
      {open.isError ? (
        <p role="alert" className="pb-1 text-caption text-danger">
          {failureMessage(open.error)}
        </p>
      ) : null}
    </motion.li>
  );
}

/** The last five meetings and what happened to each note. */
export function NotesSection({ focusedMeetingId }: { readonly focusedMeetingId: string | null }) {
  const notes = useRecentNotes();
  return (
    <TraySection title="Last notes">
      {notes.isPending ? <TraySkeleton rows={RECENT_NOTE_LIMIT} label="Loading notes" /> : null}
      <TrayReadError query={notes} />
      {notes.data?.length === 0 ? (
        <TrayQuiet>Notes appear here a few minutes after a call ends.</TrayQuiet>
      ) : null}
      <ul className="flex flex-col">
        {notes.data?.map((note) => (
          <NoteRow
            key={note.meeting_id}
            note={note}
            isFocused={note.meeting_id === focusedMeetingId}
          />
        ))}
      </ul>
    </TraySection>
  );
}
