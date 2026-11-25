import { Fragment, type ReactNode, useId } from "react";
import type { CiteView } from "../client/schema";
import { CitationChips } from "./citation-chip";

/** A titled part of the notes with its row count. Renders nothing when it has no rows. */
export function NoteSection({
  title,
  count,
  children,
}: {
  readonly title: string;
  readonly count: number;
  readonly children: ReactNode;
}) {
  const headingId = useId();
  if (count === 0) return null;
  return (
    <section aria-labelledby={headingId} className="mt-6">
      <div className="mb-1.5 flex items-baseline gap-2">
        <h3 id={headingId} className="text-body font-semibold">
          {title}
        </h3>
        <span className="font-mono text-caption text-muted tabular-nums">{count}</span>
      </div>
      {children}
    </section>
  );
}

/**
 * One read-only row: a glyph, the text, a second line of detail, and its citation chips. Rows have
 * no checkbox, as nothing stores an item's state yet.
 */
export function NoteRow({
  glyph,
  detail = [],
  cites,
  children,
}: {
  /** A text mark, such as • or ◆. Decorative: the section heading names the kind. */
  readonly glyph: string;
  /** Short facts for the second line, joined with a dot. */
  readonly detail?: readonly ReactNode[];
  readonly cites: readonly CiteView[];
  readonly children: ReactNode;
}) {
  return (
    <li className="grid grid-cols-[1.25rem_minmax(0,1fr)_auto] items-start gap-2.5 py-1.5">
      <span aria-hidden className="pt-px text-center text-caption text-muted">
        {glyph}
      </span>
      <div className="min-w-0 select-text">
        <p>{children}</p>
        {detail.length === 0 ? null : (
          <p className="mt-0.5 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-caption text-muted">
            {detail.map((fact, index) => (
              // The facts are fixed per row and never reorder.
              <Fragment key={index}>
                {index === 0 ? null : <span aria-hidden>·</span>}
                {fact}
              </Fragment>
            ))}
          </p>
        )}
      </div>
      <CitationChips cites={cites} />
    </li>
  );
}

/** A list of rows. */
export function NoteRows({ children }: { readonly children: ReactNode }) {
  return <ul className="flex flex-col">{children}</ul>;
}
