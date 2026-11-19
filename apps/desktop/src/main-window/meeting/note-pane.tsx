import { AsyncView, Button, Textarea } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import { useEditNote, useNote } from "../client/queries";
import type { Note } from "../client/schema";

/** Reading, or editing a draft that started from one revision of the note. */
type NoteEditing =
  | { readonly mode: "reading" }
  | { readonly mode: "editing"; readonly draft: string; readonly fromRevision: number };

function NoteReading({ note, onEdit }: { readonly note: Note; readonly onEdit: () => void }) {
  return (
    <div className="flex flex-col gap-3 pb-6">
      <div>
        <Button size="sm" variant="ghost" className="bg-tint" onClick={onEdit}>
          Edit note
        </Button>
      </div>
      <article className="max-w-[72ch] cursor-text whitespace-pre-wrap select-text">
        {note.markdown}
      </article>
    </div>
  );
}

function NoteBody({ meetingId, note }: { readonly meetingId: string; readonly note: Note }) {
  const [editing, setEditing] = useState<NoteEditing>({ mode: "reading" });
  const edit = useEditNote(meetingId);
  if (editing.mode === "reading") {
    return (
      <NoteReading
        note={note}
        onEdit={() => {
          setEditing({ mode: "editing", draft: note.markdown, fromRevision: note.revision });
        }}
      />
    );
  }
  const save = () => {
    edit.mutate(
      { expectedRevision: editing.fromRevision, oldText: note.markdown, newText: editing.draft },
      {
        onSuccess: () => {
          setEditing({ mode: "reading" });
        },
      },
    );
  };
  return (
    <div className="flex flex-col gap-3 pb-6">
      <Textarea
        aria-label="Note"
        className="min-h-[40dvh] max-w-[72ch] font-mono"
        value={editing.draft}
        onChange={(event) => {
          setEditing({ ...editing, draft: event.target.value });
        }}
      />
      {edit.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(edit.error)}
        </p>
      ) : null}
      <div className="flex gap-2">
        <Button
          size="sm"
          disabled={edit.isPending || editing.draft === note.markdown}
          onClick={save}
        >
          Save
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            edit.reset();
            setEditing({ mode: "reading" });
          }}
        >
          Cancel
        </Button>
      </div>
    </div>
  );
}

/** The meeting's note, with corrections saved against the revision they started from. */
export function NotePane({ meetingId }: { readonly meetingId: string }) {
  const note = useNote(meetingId);
  return (
    <AsyncView
      state={asyncState(note, (read) => read === null || read.markdown.trim() === "")}
      loadingLabel="Reading the note"
      empty={{ title: "No note yet", children: "It appears here when the summary is written." }}
    >
      {(read) => (read === null ? null : <NoteBody meetingId={meetingId} note={read} />)}
    </AsyncView>
  );
}
