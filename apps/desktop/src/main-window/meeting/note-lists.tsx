import type { CaptionFixView, DecisionView, OpenQuestionView } from "../client/schema";
import { CitationChips } from "./citation-chip";
import { NoteRow, NoteRows, NoteSection } from "./note-rows";

export function Decisions({ decisions }: { readonly decisions: readonly DecisionView[] }) {
  return (
    <NoteSection title="Decisions" count={decisions.length}>
      <NoteRows>
        {decisions.map((decision, index) => (
          // The notes never change in place, so a row's place is its identity.
          <NoteRow key={index} glyph="◆" cites={decision.cites}>
            {decision.decision}
          </NoteRow>
        ))}
      </NoteRows>
    </NoteSection>
  );
}

export function OpenQuestions({ questions }: { readonly questions: readonly OpenQuestionView[] }) {
  return (
    <NoteSection title="Open questions" count={questions.length}>
      <NoteRows>
        {questions.map((question, index) => (
          // The notes never change in place, so a row's place is its identity.
          <NoteRow key={index} glyph="?" cites={question.cites}>
            {question.question}
          </NoteRow>
        ))}
      </NoteRows>
    </NoteSection>
  );
}

/** heard → likely; a guess the model is unsure of says "may have meant". */
function CaptionFixRow({ fix }: { readonly fix: CaptionFixView }) {
  return (
    <li className="grid grid-cols-[1.25rem_minmax(0,1fr)_auto] items-start gap-2.5 py-1.5">
      <span aria-hidden className="pt-px text-center text-caption text-muted">
        ≈
      </span>
      <p className="min-w-0 select-text">
        <span className="sr-only">The captions heard </span>
        <s className="text-muted">"{fix.heard}"</s>
        <span aria-hidden className="px-1.5 text-muted">
          →
        </span>
        {fix.is_unsure ? (
          <span className="text-muted">may have meant </span>
        ) : (
          <span className="sr-only">, likely </span>
        )}
        "{fix.likely}"
      </p>
      <CitationChips cites={fix.cites} />
    </li>
  );
}

/** Words the captions may have got wrong: rarely needed, so collapsed and last. */
export function CaptionFixes({ fixes }: { readonly fixes: readonly CaptionFixView[] }) {
  if (fixes.length === 0) return null;
  const words = fixes.length === 1 ? "word" : "words";
  return (
    <details className="group mt-6">
      <summary className="w-fit cursor-pointer list-none rounded-sm text-caption text-muted hover:text-ink [&::-webkit-details-marker]:hidden">
        <span aria-hidden className="inline-block w-3 group-open:hidden">
          ▸
        </span>
        <span aria-hidden className="hidden w-3 group-open:inline-block">
          ▾
        </span>
        {fixes.length} {words} the captions may have misheard
      </summary>
      <div className="mt-1.5">
        <NoteRows>
          {fixes.map((fix, index) => (
            // The notes never change in place, so a row's place is its identity.
            <CaptionFixRow key={index} fix={fix} />
          ))}
        </NoteRows>
      </div>
    </details>
  );
}
