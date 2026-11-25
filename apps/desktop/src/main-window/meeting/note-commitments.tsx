import { Badge } from "@lifefs/ui";
import type { ReactNode } from "react";
import type { CommitmentStrength, CommitmentView } from "../client/schema";
import { NoteRow, NoteRows, NoteSection } from "./note-rows";

/** A firm promise needs no mark; a softer one says how soft, with a glyph and a word. */
function StrengthBadge({ strength }: { readonly strength: CommitmentStrength }) {
  switch (strength) {
    case "committed":
      return null;
    case "hedged":
      return (
        <Badge tone="neutral" className="bg-warning-soft text-warning">
          <span aria-hidden>~</span> hedged
        </Badge>
      );
    case "aspirational":
      return (
        <Badge tone="neutral">
          <span aria-hidden>◌</span> aspirational
        </Badge>
      );
  }
}

function commitmentDetail(commitment: CommitmentView): ReactNode[] {
  const detail: ReactNode[] = [];
  if (commitment.recipient !== null) detail.push(`for ${commitment.recipient}`);
  if (commitment.due !== null) detail.push(`due ${commitment.due}`);
  if (commitment.strength !== "committed") {
    detail.push(<StrengthBadge strength={commitment.strength} />);
  }
  return detail;
}

/** What the owner promised in the call, first, since it is theirs to do. */
export function ForYou({ commitments }: { readonly commitments: readonly CommitmentView[] }) {
  return (
    <NoteSection title="For you" count={commitments.length}>
      <NoteRows>
        {commitments.map((commitment, index) => (
          // The notes never change in place, so a row's place is its identity.
          <NoteRow
            key={index}
            glyph="•"
            detail={commitmentDetail(commitment)}
            cites={commitment.cites}
          >
            {commitment.task}
          </NoteRow>
        ))}
      </NoteRows>
    </NoteSection>
  );
}
