import { AsyncView, Badge, type BadgeTone, Button, Checkbox, Confirm, Select } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import type { VoiceMemory } from "../client/api";
import {
  useAssignSpeaker,
  useMeetingSpeakers,
  useMergeSpeakers,
  usePeople,
} from "../client/queries";
import type { MeetingSpeaker, Person, SpeakerIdentity } from "../client/schema";
import { clockOf } from "./transcript";

function identityBadge(identity: SpeakerIdentity): { tone: BadgeTone; word: string } {
  switch (identity) {
    case "unassigned":
      return { tone: "neutral", word: "Not named" };
    case "suggested":
      return { tone: "info", word: "Suggested" };
    case "auto_labelled":
      return { tone: "working", word: "Matched by voice" };
    case "confirmed":
      return { tone: "success", word: "Confirmed" };
    case "marked_unknown":
      return { tone: "neutral", word: "Unknown" };
  }
}

function speakerTitle(speaker: MeetingSpeaker): string {
  return speaker.name ?? `Speaker ${String(speaker.speaker + 1)}`;
}

/** A merge removes the speaker, so the owner confirms the target first. */
type MergePrompt =
  | { readonly step: "closed" }
  | { readonly step: "confirming"; readonly into: MeetingSpeaker };

function MergeControl({
  speaker,
  others,
  onMerge,
}: {
  readonly speaker: MeetingSpeaker;
  readonly others: readonly MeetingSpeaker[];
  readonly onMerge: (intoSpeaker: number) => void;
}) {
  const [prompt, setPrompt] = useState<MergePrompt>({ step: "closed" });
  return (
    <>
      <Select
        aria-label={`Merge ${speakerTitle(speaker)} into`}
        className="w-44"
        placeholder="Merge into…"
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
      ) : null}
    </>
  );
}

function SpeakerHeading({ speaker }: { readonly speaker: MeetingSpeaker }) {
  const badge = identityBadge(speaker.identity);
  return (
    <div className="flex items-center gap-2">
      <span className="font-semibold">{speakerTitle(speaker)}</span>
      <Badge tone={badge.tone}>{badge.word}</Badge>
      {speaker.spoken_ms === null ? null : (
        <span className="font-mono text-caption text-muted">
          {clockOf(speaker.spoken_ms)} spoken
        </span>
      )}
    </div>
  );
}

function AssignControl({
  speaker,
  people,
  isPending,
  onAssign,
}: {
  readonly speaker: MeetingSpeaker;
  readonly people: readonly Person[];
  readonly isPending: boolean;
  readonly onAssign: (personId: string, voice: VoiceMemory) => void;
}) {
  const [personId, setPersonId] = useState<string | undefined>(speaker.person_id ?? undefined);
  // A voice is enrolled only when the owner asks, so the choice starts at "skip".
  const [voice, setVoice] = useState<VoiceMemory>("skip");
  return (
    <>
      <Select
        aria-label={`Person for ${speakerTitle(speaker)}`}
        className="w-48"
        placeholder="Choose a person"
        value={personId}
        options={people.map((person) => ({ value: person.id, label: person.name }))}
        onValueChange={setPersonId}
      />
      <Checkbox
        label="Remember voice"
        checked={voice === "remember"}
        onCheckedChange={(isChecked) => {
          setVoice(isChecked ? "remember" : "skip");
        }}
      />
      <Button
        size="sm"
        disabled={personId === undefined || isPending}
        onClick={() => {
          if (personId !== undefined) onAssign(personId, voice);
        }}
      >
        Assign
      </Button>
    </>
  );
}

function SpeakerRow({
  meetingId,
  speaker,
  others,
  people,
}: {
  readonly meetingId: string;
  readonly speaker: MeetingSpeaker;
  readonly others: readonly MeetingSpeaker[];
  readonly people: readonly Person[];
}) {
  const assign = useAssignSpeaker(meetingId);
  const merge = useMergeSpeakers(meetingId);
  const failure = assign.isError ? assign.error : merge.isError ? merge.error : null;
  return (
    <li className="flex flex-col gap-2 border-b border-line py-3">
      <SpeakerHeading speaker={speaker} />
      <div className="flex flex-wrap items-center gap-2">
        <AssignControl
          speaker={speaker}
          people={people}
          isPending={assign.isPending}
          onAssign={(personId, voice) => {
            assign.mutate({ speaker: speaker.speaker, personId, voice });
          }}
        />
        {others.length === 0 ? null : (
          <MergeControl
            speaker={speaker}
            others={others}
            onMerge={(intoSpeaker) => {
              merge.mutate({ fromSpeaker: speaker.speaker, intoSpeaker });
            }}
          />
        )}
      </div>
      {failure === null ? null : (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(failure)}
        </p>
      )}
    </li>
  );
}

/** Who spoke: name each diarised speaker, remember a voice, or merge two speakers. */
export function SpeakersPanel({ meetingId }: { readonly meetingId: string }) {
  const speakers = useMeetingSpeakers(meetingId);
  const people = usePeople();
  return (
    <AsyncView
      state={asyncState(speakers, (listed) => listed.length === 0)}
      loadingLabel="Reading the speakers"
      empty={{
        title: "No speakers yet",
        children: "They appear here when the recording is split by voice.",
      }}
    >
      {(listed) => (
        <ul className="flex max-w-[640px] flex-col pb-6">
          {listed.map((speaker) => (
            <SpeakerRow
              key={speaker.speaker}
              meetingId={meetingId}
              speaker={speaker}
              others={listed.filter((other) => other.speaker !== speaker.speaker)}
              people={people.data ?? []}
            />
          ))}
        </ul>
      )}
    </AsyncView>
  );
}
