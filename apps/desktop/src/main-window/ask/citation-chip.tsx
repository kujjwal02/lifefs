import { cn } from "@lifefs/ui";
import { type ReactNode, useState } from "react";
import { failureMessage } from "../../server/api";
import { useLibraryClient } from "../client/queries";
import { meetingView, useNavigation } from "../view";
import { pageBefore } from "./citations";

type ChipState =
  | { readonly status: "ready" }
  | { readonly status: "opening" }
  | { readonly status: "failed"; readonly message: string };

function chipTitle(chip: ChipState): string {
  switch (chip.status) {
    case "ready":
      return "Open the meeting at this line";
    case "opening":
      return "Opening the meeting";
    case "failed":
      return chip.message;
  }
}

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
  const { api } = useLibraryClient();
  const navigation = useNavigation();
  const [chip, setChip] = useState<ChipState>({ status: "ready" });

  const open = () => {
    setChip({ status: "opening" });
    api.transcript({ meetingId, afterSeq: pageBefore(seq) }).then(
      (page) => {
        const citedLine = page.lines.find((line) => line.seq === seq);
        setChip({ status: "ready" });
        // A line that has left the transcript still opens its meeting, at the start.
        navigation.show(meetingView(meetingId, citedLine?.start_ms ?? 0));
      },
      (error: unknown) => {
        setChip({ status: "failed", message: failureMessage(error) });
      },
    );
  };

  return (
    <button
      type="button"
      title={chipTitle(chip)}
      aria-label={`Source ${String(chipNumber)}: ${chipTitle(chip)}`}
      disabled={chip.status === "opening"}
      onClick={open}
      className={cn(
        "mx-0.5 inline-flex h-4.5 min-w-4.5 items-center justify-center rounded-sm bg-accent-soft px-1 align-text-top text-caption font-medium text-accent tabular-nums",
        "transition-colors duration-(--duration-press) hover:bg-accent hover:text-on-accent disabled:opacity-50",
        chip.status === "failed" && "bg-tint-strong text-danger",
      )}
    >
      {chipNumber}
    </button>
  );
}
