import { Empty, Notice } from "@lifefs/ui";
import type { NotesBody, NotesFailure, NotesState } from "../client/schema";
import { ActionItems } from "./note-actions";
import { ForYou } from "./note-commitments";
import { CaptionFixes, Decisions, OpenQuestions } from "./note-lists";
import { NoteMeta } from "./note-meta";

/** Why the summary step stopped, in the owner's words, with what to do when there is something. */
function failureWords(failure: NotesFailure): string {
  switch (failure) {
    case "truncated":
      return "The model's reply stopped at its length limit before the notes were complete.";
    case "reply_rejected":
      return "The model's reply still broke the notes rules after it was asked to repair them.";
    case "not_installed":
      return "The agent CLI is not installed. Install it, then check the model in Settings.";
    case "environment":
      return "The login shell environment could not be loaded. Check the shell startup files.";
    case "sign_in":
      return "The agent CLI is not signed in. Run it in a terminal and sign in.";
    case "rate_limit":
      return "The model's usage limit is reached. The notes can be made once it resets.";
    case "unavailable":
      return "The model service was unavailable when the summary step ran.";
    case "exited":
      return "The agent CLI stopped before it replied. Check that it runs in a terminal.";
    case "timeout":
      return "The model gave no reply before the deadline.";
    case "invalid_reply":
      return "The model's reply did not match the notes format, even after a repair turn.";
    case "rejected":
      return "The model provider refused the call.";
  }
}

/** The generated notes: summary first, then what the owner acts on, then the rest. */
function NotesBodyView({ notes }: { readonly notes: NotesBody }) {
  return (
    <div className="max-w-note">
      {notes.summary.trim() === "" ? null : (
        <p className="text-title text-pretty select-text">{notes.summary}</p>
      )}
      <ForYou commitments={notes.my_commitments} />
      <ActionItems items={notes.action_items} />
      <Decisions decisions={notes.decisions} />
      <OpenQuestions questions={notes.open_questions} />
      <CaptionFixes fixes={notes.caption_fixes} />
    </div>
  );
}

/** The summary step's notes in each state it can leave them. */
export function GeneratedNotes({ state }: { readonly state: NotesState }) {
  switch (state.kind) {
    case "pending":
      return (
        <Empty title="No notes yet" className="py-6">
          The summary step writes them once the transcript is done. It needs a model, chosen in
          Settings.
        </Empty>
      );
    case "will_not_extract":
      return (
        <Empty title="No notes for this call" className="py-6">
          {state.reason === "call_too_short"
            ? "The call is too short for a summary."
            : "The summary step is off. Choose a model in Settings to turn it on."}
        </Empty>
      );
    case "ready":
      return (
        <>
          <NoteMeta madeAt={state.made_at} quotes={state.quotes} />
          <NotesBodyView notes={state.notes} />
        </>
      );
    case "outdated":
      return (
        <>
          <NoteMeta madeAt={state.made_at} />
          <Notice className="mb-4 max-w-note">
            These notes were made from an earlier transcript, so they do not link to its lines.
          </Notice>
          <NotesBodyView notes={state.notes} />
        </>
      );
    case "empty":
      return (
        <>
          <NoteMeta madeAt={state.made_at} />
          <p className="text-body text-muted">Nothing to act on from this call.</p>
        </>
      );
    case "partial":
      return (
        <>
          <NoteMeta madeAt={state.made_at} />
          <Notice className="max-w-note">
            The summary step did not finish. {failureWords(state.failure)}
          </Notice>
        </>
      );
  }
}
