// The changes that take a speaker's name away or remove the speaker: mark unknown and merge.
import { Confirm, Select } from "@lifefs/ui";
import { type ReactNode, useState } from "react";
import type { MeetingSpeaker } from "../client/schema";
import { DialogHold } from "../shell-holds";
import { speakerTitle } from "./speaker-heading";
import { MarkUnknownControl } from "./speaker-mark-unknown";

/** A merge removes the speaker, so the owner confirms the target first. */
type MergePrompt =
  | { readonly step: "closed" }
  | { readonly step: "confirming"; readonly into: MeetingSpeaker };

/**
 * `isMerging` holds every merge control while one merge runs, so no merge starts from or into a
 * speaker that is about to go.
 */
function MergeControl({
  speaker,
  others,
  isMerging,
  onMerge,
}: {
  readonly speaker: MeetingSpeaker;
  readonly others: readonly MeetingSpeaker[];
  readonly isMerging: boolean;
  readonly onMerge: (intoSpeaker: number) => void;
}) {
  const [prompt, setPrompt] = useState<MergePrompt>({ step: "closed" });
  return (
    <>
      <Select
        aria-label={`Merge ${speakerTitle(speaker)} into`}
        className="w-44"
        placeholder="Merge into…"
        isPending={isMerging}
        value={undefined}
        options={others.map((other) => ({
          value: String(other.speaker),
          label: speakerTitle(other),
        }))}
        onValueChange={(picked) => {
          const into = others.find((other) => String(other.speaker) === picked);
          if (into !== undefined) setPrompt({ step: "confirming", into });
        }}
      />
      {prompt.step === "confirming" ? (
        <DialogHold>
          <Confirm
            open
            onOpenChange={(isOpen) => {
              if (!isOpen) setPrompt({ step: "closed" });
            }}
            title={`Merge ${speakerTitle(speaker)} into ${speakerTitle(prompt.into)}?`}
            description={`Every line of ${speakerTitle(speaker)} moves to ${speakerTitle(prompt.into)}. This cannot be undone.`}
            action="Merge"
            tone="danger"
            onConfirm={() => {
              onMerge(prompt.into.speaker);
              setPrompt({ step: "closed" });
            }}
          />
        </DialogHold>
      ) : null}
    </>
  );
}

/** The changes that drop the speaker's name or the speaker itself, apart from naming them. */
export function SpeakerChanges({
  speaker,
  others,
  isMarking,
  isMerging,
  onMark,
  onMerge,
}: {
  readonly speaker: MeetingSpeaker;
  readonly others: readonly MeetingSpeaker[];
  readonly isMarking: boolean;
  readonly isMerging: boolean;
  readonly onMark: () => void;
  readonly onMerge: (intoSpeaker: number) => void;
}): ReactNode {
  const canMark = speaker.identity !== "marked_unknown";
  const canMerge = others.length > 0;
  if (!canMark && !canMerge) return null;
  return (
    <div className="flex flex-wrap items-center gap-2">
      {canMark ? (
        <MarkUnknownControl
          speakerTitle={speakerTitle(speaker)}
          isPending={isMarking}
          onMark={onMark}
        />
      ) : null}
      {canMerge ? (
        <MergeControl speaker={speaker} others={others} isMerging={isMerging} onMerge={onMerge} />
      ) : null}
    </div>
  );
}
