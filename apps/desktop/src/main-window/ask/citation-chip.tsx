import { cn } from "@lifefs/ui";
import type { ReactNode } from "react";
import { meetingLineView, useNavigation } from "../view";

/** A numbered source. A click opens the cited meeting at the cited line. */
export function CitationChip({
  meetingId,
  seq,
  chipNumber,
}: {
  readonly meetingId: string;
  readonly seq: number;
  readonly chipNumber: number;
}): ReactNode {
  const navigation = useNavigation();
  return (
    <button
      type="button"
      title="Open the meeting at this line"
      aria-label={`Source ${String(chipNumber)}: open the meeting at this line`}
      onClick={() => {
        navigation.show(meetingLineView(meetingId, seq));
      }}
      className={cn(
        "mx-0.5 inline-flex h-4.5 min-w-4.5 items-center justify-center rounded-sm bg-accent-soft px-1 align-text-top text-caption font-medium text-accent tabular-nums",
        "transition-colors duration-(--duration-press) hover:bg-accent hover:text-on-accent",
      )}
    >
      {chipNumber}
    </button>
  );
}
