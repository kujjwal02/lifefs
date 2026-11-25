import { Button, Notice, Textarea } from "@lifefs/ui";
import { failureMessage } from "../../server/api";
import { useSaveOwnerNotes } from "../client/note-queries";
import type { OwnerNotesState } from "../client/schema";
import { useFocusOnMount } from "../focus-on-mount";
import { useDraftHold } from "../shell-holds";

/** A draft of the owner's notes and the saved revision and text it started from. */
export interface OwnerNotesDraft {
  readonly draft: string;
  /** 0 when the draft started from no saved notes. */
  readonly fromRevision: number;
  readonly fromText: string;
}

/** The saved revision and text, as a draft starts from them. A blank state is revision 0. */
export function savedOf(notes: OwnerNotesState): Omit<OwnerNotesDraft, "draft"> {
  switch (notes.kind) {
    case "blank":
      return { fromRevision: 0, fromText: "" };
    case "written":
      return { fromRevision: notes.revision, fromText: notes.markdown };
  }
}

/** Shown when the notes moved on under the draft: the owner picks which version wins. */
function ChangedUnderDraft({ onKeepDraft }: { readonly onKeepDraft: () => void }) {
  return (
    <Notice
      action={
        <Button size="sm" variant="tinted" onClick={onKeepDraft}>
          Keep my draft
        </Button>
      }
    >
      Your notes changed while you edited them. Keep my draft, then Save, to replace the new
      version. Cancel shows the new version.
    </Notice>
  );
}

function EditorActions({
  canSave,
  isSaving,
  onSave,
  onCancel,
}: {
  readonly canSave: boolean;
  readonly isSaving: boolean;
  readonly onSave: () => void;
  readonly onCancel: () => void;
}) {
  return (
    <div className="flex gap-2">
      <Button size="sm" disabled={!canSave} isPending={isSaving} onClick={onSave}>
        Save
      </Button>
      {/* Leaving mid-save would drop the save's result while the server still writes it. */}
      <Button size="sm" variant="ghost" isPending={isSaving} onClick={onCancel}>
        Cancel
      </Button>
    </div>
  );
}

/**
 * Edits a draft of the owner's notes and saves it against the revision it started from. A blank
 * draft saves too: it clears the notes.
 */
export function OwnerNotesEditor({
  meetingId,
  notes,
  draft,
  onDraft,
  onDone,
}: {
  readonly meetingId: string;
  readonly notes: OwnerNotesState;
  readonly draft: OwnerNotesDraft;
  readonly onDraft: (draft: OwnerNotesDraft) => void;
  readonly onDone: () => void;
}) {
  const save = useSaveOwnerNotes(meetingId);
  useDraftHold(draft.draft === draft.fromText ? "none" : "unsaved");
  const editor = useFocusOnMount<HTMLTextAreaElement>();
  const saved = savedOf(notes);
  const isCurrent = saved.fromRevision === draft.fromRevision;
  return (
    <div className="flex flex-col gap-3">
      <Textarea
        ref={editor}
        aria-label="Your notes"
        className="min-h-40 font-mono"
        value={draft.draft}
        onChange={(event) => {
          onDraft({ ...draft, draft: event.target.value });
        }}
      />
      {isCurrent ? null : (
        <ChangedUnderDraft
          onKeepDraft={() => {
            save.reset();
            onDraft({ ...draft, ...saved });
            // The notice and its button go, so focus returns to the draft it kept.
            editor.current?.focus();
          }}
        />
      )}
      {save.isError && isCurrent ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(save.error)}
        </p>
      ) : null}
      <EditorActions
        canSave={isCurrent && draft.draft !== saved.fromText}
        isSaving={save.isPending}
        onSave={() => {
          save.mutate(
            { expectedRevision: draft.fromRevision, markdown: draft.draft },
            { onSuccess: onDone },
          );
        }}
        onCancel={onDone}
      />
    </div>
  );
}
