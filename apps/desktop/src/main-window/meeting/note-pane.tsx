import { AsyncView, Button, Notice, Textarea } from "@lifefs/ui";
import { useId, useState } from "react";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import { useEditNote, useNote } from "../client/queries";
import type { Note } from "../client/schema";
import { useFocusOnMount } from "../focus-on-mount";
import { useDraftHold } from "../shell-holds";
import type { CiteTarget } from "./cite-target";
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
          {isBlankNote(note.markdown) ? "Write note" : "Edit note"}
        </Button>
      </div>
      {isBlankNote(note.markdown) ? (
        <p className="text-muted">The note is blank.</p>
      ) : (
        <NoteMarkdown markdown={note.markdown} />
      )}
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

/** `blankHintId` names the line that says why a blank draft cannot be saved, while it shows. */
function EditorActions({
  canSave,
  isSaving,
  blankHintId,
  onSave,
  onCancel,
}: {
  readonly canSave: boolean;
  readonly isSaving: boolean;
  readonly blankHintId: string | null;
  readonly onSave: () => void;
  readonly onCancel: () => void;
}) {
  return (
    <>
      {blankHintId === null ? null : (
        <p id={blankHintId} className="text-caption text-muted">
          A note cannot be empty. Keep at least one line.
        </p>
      )}
      <div className="flex gap-2">
        <Button size="sm" disabled={!canSave} isPending={isSaving} onClick={onSave}>
          Save
        </Button>
        {/* Leaving mid-save would drop the save's result while the server still writes it. */}
        <Button size="sm" variant="ghost" isPending={isSaving} onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </>
  );
}

/** Saves `draft` against the revision it started from; `onDone` runs once it is saved. */
function useSaveDraft(meetingId: string, draft: Draft, onDone: () => void) {
  const edit = useEditNote(meetingId);
  const save = () => {
    edit.mutate(
      { expectedRevision: draft.fromRevision, oldText: draft.fromText, newText: draft.draft },
      { onSuccess: onDone },
    );
  };
  return { edit, save };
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
  const { edit, save } = useSaveDraft(meetingId, draft, onDone);
  useDraftHold(draft.draft === draft.fromText ? "none" : "unsaved");
  const editor = useFocusOnMount<HTMLTextAreaElement>();
  const isCurrent = note.revision === draft.fromRevision;
  const isEmpty = isBlankNote(draft.draft);
  const emptyHintId = useId();
  return (
    // The draft fills its tab, so Save stays in view at the smallest window.
    <div className="flex h-full flex-col gap-3 pb-6">
      <Textarea
        ref={editor}
        aria-label="Note"
        aria-describedby={isEmpty ? emptyHintId : undefined}
        className="min-h-24 max-w-note flex-1 font-mono"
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
        canSave={isCurrent && !isEmpty && draft.draft !== note.markdown}
        isSaving={edit.isPending}
        blankHintId={isEmpty ? emptyHintId : null}
        onSave={save}
        onCancel={onDone}
      />
    </div>
  );
}

/**
 * A blank note, as from another client or an empty summary, still shows Write note. A blank
 * draft is not saved, as the server has no rule for a blank edit.
 */
function isBlankNote(markdown: string): boolean {
  return markdown.trim() === "";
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
export function NotePane({
  meetingId,
}: {
  readonly meetingId: string;
  // The typed note pane opens its citations here; this pane has none yet.
  readonly onCite: (cite: CiteTarget) => void;
}) {
  const note = useNote(meetingId);
  return (
    <AsyncView
      state={asyncState(note, (read) => read === null)}
      loadingLabel="Reading the note"
      empty={{ title: "No note yet", children: "It appears here when the summary is written." }}
    >
      {(read) => (read === null ? null : <NoteBody meetingId={meetingId} note={read} />)}
    </AsyncView>
  );
}
