import { AsyncView, Button, Skeleton } from "@lifefs/ui";
import { useId, useState } from "react";
import { useShownTimes } from "../../shell/shown-zone";
import { asyncState, filledState } from "../../server/queries";
import { useOwnerNotes } from "../client/note-queries";
import { useNote } from "../client/queries";
import type { OwnerNotesState, OwnerNotesView } from "../client/schema";
import { useFocusOnMount } from "../focus-on-mount";
import { NoteMarkdown } from "./note-markdown";
import { OwnerNotesEditor, type OwnerNotesDraft, savedOf } from "./owner-notes-editor";

/**
 * Where focus goes when a mode opens. Leaving the editor removes the control that had focus, so
 * the reading view takes it back on its edit button; a page that just opened leaves focus alone.
 */
type FocusOnOpen = "keep" | "edit_button";

/** Reading, or editing a draft that started from one revision of the owner's notes. */
type OwnerNotesEditing =
  | { readonly mode: "reading"; readonly focus: FocusOnOpen }
  | ({ readonly mode: "editing" } & OwnerNotesDraft);

/** When the owner last saved, in the shown zone; nothing for notes never saved. */
function SavedAt({ notes }: { readonly notes: OwnerNotesState }) {
  const times = useShownTimes();
  switch (notes.kind) {
    case "blank":
      return null;
    case "written":
      return <p className="text-caption text-muted">Saved {times.dayClock(notes.written_at)}</p>;
  }
}

/** The saved markdown, or `null` when there is none to show: never saved, or saved blank. */
function shownMarkdown(notes: OwnerNotesState): string | null {
  switch (notes.kind) {
    case "blank":
      return null;
    case "written":
      return notes.markdown.trim() === "" ? null : notes.markdown;
  }
}

function OwnerNotesReading({
  notes,
  focus,
  onEdit,
}: {
  readonly notes: OwnerNotesState;
  readonly focus: FocusOnOpen;
  readonly onEdit: () => void;
}) {
  const editButton = useFocusOnMount<HTMLButtonElement>({ isWanted: focus === "edit_button" });
  const markdown = shownMarkdown(notes);
  return (
    <div className="flex flex-col items-start gap-3">
      <SavedAt notes={notes} />
      {markdown === null ? (
        <p className="text-body text-muted italic">Notes you write about this call show here.</p>
      ) : (
        <NoteMarkdown markdown={markdown} />
      )}
      <Button ref={editButton} size="sm" variant="tinted" onClick={onEdit}>
        {markdown === null ? "Write notes" : "Edit notes"}
      </Button>
    </div>
  );
}

/** The vault note as it stands now, read once the disclosure opens. */
function VaultNote({ meetingId }: { readonly meetingId: string }) {
  const note = useNote(meetingId);
  return (
    <AsyncView
      state={asyncState(note, (read) => read === null)}
      loadingLabel="Reading the vault note"
      empty={{ title: "No vault note", children: "The vault note is no longer stored." }}
    >
      {(read) => (read === null ? null : <NoteMarkdown markdown={read.markdown} />)}
    </AsyncView>
  );
}

/**
 * The vault note the owner edited before typed notes, read-only. It mounts only when opened, so
 * a closed disclosure reads nothing.
 */
function EarlierVaultNote({
  meetingId,
  editCount,
}: {
  readonly meetingId: string;
  readonly editCount: number;
}) {
  const [disclosure, setDisclosure] = useState<"closed" | "open">("closed");
  return (
    <details
      className="group mt-5"
      onToggle={(event) => {
        setDisclosure(event.currentTarget.open ? "open" : "closed");
      }}
    >
      <summary className="w-fit cursor-pointer list-none rounded-sm text-caption text-muted hover:text-ink [&::-webkit-details-marker]:hidden">
        <span aria-hidden className="inline-block w-3 group-open:hidden">
          ▸
        </span>
        <span aria-hidden className="hidden w-3 group-open:inline-block">
          ▾
        </span>
        Vault note, with your {String(editCount)} earlier {editCount === 1 ? "edit" : "edits"}
      </summary>
      <div className="mt-2">
        {disclosure === "open" ? <VaultNote meetingId={meetingId} /> : null}
      </div>
    </details>
  );
}

function OwnerNotesBody({
  meetingId,
  view,
}: {
  readonly meetingId: string;
  readonly view: OwnerNotesView;
}) {
  const [editing, setEditing] = useState<OwnerNotesEditing>({ mode: "reading", focus: "keep" });
  switch (editing.mode) {
    case "reading":
      return (
        <OwnerNotesReading
          notes={view.notes}
          focus={editing.focus}
          onEdit={() => {
            const saved = savedOf(view.notes);
            setEditing({ mode: "editing", draft: saved.fromText, ...saved });
          }}
        />
      );
    case "editing":
      return (
        <OwnerNotesEditor
          meetingId={meetingId}
          notes={view.notes}
          draft={editing}
          onDraft={(draft) => {
            setEditing({ mode: "editing", ...draft });
          }}
          onDone={() => {
            setEditing({ mode: "reading", focus: "edit_button" });
          }}
        />
      );
  }
}

/** The owner's own markdown notes, under the generated ones, saved against the revision read. */
export function OwnerNotes({ meetingId }: { readonly meetingId: string }) {
  const ownerNotes = useOwnerNotes(meetingId);
  const headingId = useId();
  return (
    <section aria-labelledby={headingId} className="mt-8 max-w-note border-t border-line pt-4">
      <h3 id={headingId} className="mb-3 text-body font-semibold">
        Your notes
      </h3>
      <AsyncView
        state={filledState(ownerNotes)}
        loadingLabel="Reading your notes"
        loading={<Skeleton className="h-4 w-1/2" />}
      >
        {(view) => (
          <>
            <OwnerNotesBody meetingId={meetingId} view={view} />
            {view.earlier_note_edit_count > 0 ? (
              <EarlierVaultNote meetingId={meetingId} editCount={view.earlier_note_edit_count} />
            ) : null}
          </>
        )}
      </AsyncView>
    </section>
  );
}
