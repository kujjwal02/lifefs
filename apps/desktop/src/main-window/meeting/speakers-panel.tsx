import {
  AsyncView,
  Badge,
  type BadgeTone,
  Button,
  Checkbox,
  Confirm,
  Notice,
  Select,
} from "@lifefs/ui";
import { type ReactNode, useState } from "react";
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
import { DialogHold } from "../shell-holds";
import { NewPersonForSpeaker } from "./speaker-new-person";

function identityBadge(identity: SpeakerIdentity): { tone: BadgeTone; word: string } {
  switch (identity) {
    case "unassigned":
      return { tone: "neutral", word: "Not named" };
    case "suggested":
      return { tone: "info", word: "Suggested" };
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

function SpeakerHeading({ speaker }: { readonly speaker: MeetingSpeaker }) {
  const badge = identityBadge(speaker.identity);
  return (
    <div className="flex items-center gap-2">
      <span className="font-semibold">{speakerTitle(speaker)}</span>
      <Badge tone={badge.tone}>{badge.word}</Badge>
    </div>
  );
}

/** The people the assign control offers, as the people query has them. */
type PeopleChoice =
  | { readonly status: "loading" }
  | { readonly status: "failed"; readonly message: string; readonly retry: () => void }
  | { readonly status: "ready"; readonly people: readonly Person[] };

/** The person the select shows: the server's, until the owner picks another. */
type PersonPick =
  | { readonly kind: "server" }
  | { readonly kind: "picked"; readonly personId: string };

function AssignControl({
  speaker,
  people,
  isPending,
  onAssign,
}: {
  readonly speaker: MeetingSpeaker;
  readonly people: PeopleChoice;
  readonly isPending: boolean;
  readonly onAssign: (personId: string, voice: VoiceMemory, onDone: () => void) => void;
}) {
  const [pick, setPick] = useState<PersonPick>({ kind: "server" });
  // A voice is enrolled only when the owner asks, so the choice starts at "skip".
  const [voice, setVoice] = useState<VoiceMemory>("skip");
  const personId = pick.kind === "picked" ? pick.personId : (speaker.person_id ?? undefined);
  const assign = (chosenId: string) => {
    onAssign(chosenId, voice, () => {
      setPick({ kind: "server" });
    });
  };
  return (
    <>
      <Select
        aria-label={`Person for ${speakerTitle(speaker)}`}
        className="w-48"
        placeholder={people.status === "loading" ? "Loading people…" : "Choose a person"}
        disabled={people.status !== "ready"}
        value={personId}
        options={
          people.status === "ready"
            ? people.people.map((person) => ({ value: person.id, label: person.name }))
            : []
        }
        onValueChange={(picked) => {
          setPick({ kind: "picked", personId: picked });
        }}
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
          if (personId !== undefined) assign(personId);
        }}
      >
        Assign
      </Button>
      <NewPersonForSpeaker speakerTitle={speakerTitle(speaker)} onCreated={assign} />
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
  readonly people: PeopleChoice;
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
          onAssign={(personId, voice, onDone) => {
            assign.mutate({ speaker: speaker.speaker, personId, voice }, { onSuccess: onDone });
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

function usePeopleChoice(): PeopleChoice {
  const people = usePeople();
  switch (people.status) {
    case "pending":
      return { status: "loading" };
    case "error":
      return {
        status: "failed",
        message: failureMessage(people.error),
        retry: () => void people.refetch(),
      };
    case "success":
      return { status: "ready", people: people.data };
  }
}

function PeopleFailure({ people }: { readonly people: PeopleChoice }): ReactNode {
  if (people.status !== "failed") return null;
  return (
    <Notice
      tone="danger"
      action={
        <Button size="sm" variant="tinted" onClick={people.retry}>
          Try again
        </Button>
      }
    >
      People did not load, so speakers cannot be assigned. {people.message}
    </Notice>
  );
}

/** Who spoke: name each diarised speaker, remember a voice, or merge two speakers. */
export function SpeakersPanel({ meetingId }: { readonly meetingId: string }) {
  const speakers = useMeetingSpeakers(meetingId);
  const people = usePeopleChoice();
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
        <div className="flex max-w-panel flex-col gap-2 pb-6">
          <PeopleFailure people={people} />
          <ul className="flex flex-col">
            {listed.map((speaker) => (
              <SpeakerRow
                key={speaker.speaker}
                meetingId={meetingId}
                speaker={speaker}
                others={listed.filter((other) => other.speaker !== speaker.speaker)}
                people={people}
              />
            ))}
          </ul>
        </div>
      )}
    </AsyncView>
  );
}
