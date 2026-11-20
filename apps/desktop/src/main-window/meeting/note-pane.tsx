import { AsyncView, Button, Notice, Textarea } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import { useEditNote, useNote } from "../client/queries";
import type { Note } from "../client/schema";
import { useFocusOnMount } from "../focus-on-mount";
import { useDraftHold } from "../shell-holds";
import { NoteMarkdown } from "./note-markdown";

/**
 * Where focus goes when a mode opens. Leaving the editor removes the control that had focus, so
 * the reading view takes it back on Edit note; a page that just opened leaves focus alone.
 */
type FocusOnOpen = "keep" | "edit_button";

/** Reading, or editing a draft that started from one revision of the note and its text. */
type NoteEditing =
  | { readonly mode: "reading"; readonly focus: FocusOnOpen }
  | {
      readonly mode: "editing";
      readonly draft: string;
      readonly fromRevision: number;
      readonly fromText: string;
    };

function NoteReading({
  note,
  focus,
  onEdit,
}: {
  readonly note: Note;
  readonly focus: FocusOnOpen;
  readonly onEdit: () => void;
}) {
  const editButton = useFocusOnMount<HTMLButtonElement>({ isWanted: focus === "edit_button" });
  return (
    <div className="flex flex-col gap-3 pb-6">
      <div>
        <Button ref={editButton} size="sm" variant="tinted" onClick={onEdit}>
          Edit note
        </Button>
      </div>
      <NoteMarkdown markdown={note.markdown} />
    </div>
  );
}

type Draft = Extract<NoteEditing, { mode: "editing" }>;

/** Shown when the note moved on under the draft: the owner picks which version wins. */
function ChangedUnderDraft({ onKeepDraft }: { readonly onKeepDraft: () => void }) {
  return (
    <Notice
      action={
        <Button size="sm" variant="tinted" onClick={onKeepDraft}>
          Keep my draft
        </Button>
      }
    >
      The note changed while you edited it. Keep my draft, then Save, to replace the new version.
      Cancel shows the new version.
    </Notice>
  );
}

function EditorActions({
  canSave,
  onSave,
  onCancel,
}: {
  readonly canSave: boolean;
  readonly onSave: () => void;
  readonly onCancel: () => void;
}) {
  return (
    <div className="flex gap-2">
      <Button size="sm" disabled={!canSave} onClick={onSave}>
        Save
      </Button>
      <Button size="sm" variant="ghost" onClick={onCancel}>
        Cancel
      </Button>
    </div>
  );
}

function NoteEditor({
  meetingId,
  note,
  draft,
  onDraft,
  onDone,
}: {
  readonly meetingId: string;
  readonly note: Note;
  readonly draft: Draft;
  readonly onDraft: (draft: Draft) => void;
  readonly onDone: () => void;
}) {
  const edit = useEditNote(meetingId);
  useDraftHold(draft.draft === draft.fromText ? "none" : "unsaved");
  const editor = useFocusOnMount<HTMLTextAreaElement>();
  const isCurrent = note.revision === draft.fromRevision;
  const save = () => {
    edit.mutate(
      { expectedRevision: draft.fromRevision, oldText: draft.fromText, newText: draft.draft },
      { onSuccess: onDone },
    );
  };
  return (
    <div className="flex flex-col gap-3 pb-6">
      <Textarea
        ref={editor}
        aria-label="Note"
        className="min-h-[40dvh] max-w-note font-mono"
        value={draft.draft}
        onChange={(event) => {
          onDraft({ ...draft, draft: event.target.value });
        }}
      />
      {isCurrent ? null : (
        <ChangedUnderDraft
          onKeepDraft={() => {
            edit.reset();
            onDraft({ ...draft, fromRevision: note.revision, fromText: note.markdown });
            // The notice and its button go, so focus returns to the draft it kept.
            editor.current?.focus();
          }}
        />
      )}
      {edit.isError && isCurrent ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(edit.error)}
        </p>
      ) : null}
      <EditorActions
        canSave={!edit.isPending && isCurrent && draft.draft !== note.markdown}
        onSave={save}
        onCancel={onDone}
      />
    </div>
  );
}

function NoteBody({ meetingId, note }: { readonly meetingId: string; readonly note: Note }) {
  const [editing, setEditing] = useState<NoteEditing>({ mode: "reading", focus: "keep" });
  switch (editing.mode) {
    case "reading":
      return (
        <NoteReading
          note={note}
          focus={editing.focus}
          onEdit={() => {
            setEditing({
              mode: "editing",
              draft: note.markdown,
              fromRevision: note.revision,
              fromText: note.markdown,
            });
          }}
        />
      );
    case "editing":
      return (
        <NoteEditor
          meetingId={meetingId}
          note={note}
          draft={editing}
          onDraft={setEditing}
          onDone={() => {
            setEditing({ mode: "reading", focus: "edit_button" });
          }}
        />
      );
  }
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
