import { AsyncView, Button, Checkbox, Notice, Select } from "@lifefs/ui";
import { type ReactNode, useRef, useState } from "react";
import { failureMessage } from "../../server/api";
import { asyncState } from "../../server/queries";
import type { VoiceMemory } from "../client/api";
import {
  useAssignSpeaker,
  useMarkSpeakerUnknown,
  useMeetingSpeakers,
  useMergeSpeakers,
  usePeople,
} from "../client/queries";
import type { MeetingSpeaker, Person } from "../client/schema";
import { SpeakerChanges } from "./speaker-changes";
import {
  SpeakerHeading,
  type SpeakerHeadings,
  speakerTitle,
  useSpeakerHeadings,
} from "./speaker-heading";
import { focusUnlessMoved } from "../focus-on-mount";
import { NewPersonForSpeaker } from "./speaker-new-person";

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
    <div className="flex flex-wrap items-center gap-2">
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
        disabled={personId === undefined}
        isPending={isPending}
        onClick={() => {
          if (personId !== undefined) assign(personId);
        }}
      >
        Assign
      </Button>
      <NewPersonForSpeaker speakerTitle={speakerTitle(speaker)} onCreated={assign} />
    </div>
  );
}

function SpeakerRow({
  meetingId,
  speaker,
  others,
  people,
  totalMs,
  headings,
  isMerging,
  onMerge,
}: {
  readonly meetingId: string;
  readonly speaker: MeetingSpeaker;
  readonly others: readonly MeetingSpeaker[];
  readonly people: PeopleChoice;
  readonly totalMs: number;
  readonly headings: SpeakerHeadings;
  readonly isMerging: boolean;
  readonly onMerge: (intoSpeaker: number) => void;
}) {
  const assign = useAssignSpeaker(meetingId);
  const markUnknown = useMarkSpeakerUnknown(meetingId);
  const failure = [assign, markUnknown].find((change) => change.isError)?.error ?? null;
  const row = useRef<HTMLLIElement>(null);
  return (
    <li ref={row} className="flex flex-col gap-2 border-b border-line py-3">
      <SpeakerHeading
        speaker={speaker}
        totalMs={totalMs}
        headingRef={headings.refFor(speaker.speaker)}
      />
      <AssignControl
        speaker={speaker}
        people={people}
        isPending={assign.isPending}
        onAssign={(personId, voice, onDone) => {
          assign.mutate({ speaker: speaker.speaker, personId, voice }, { onSuccess: onDone });
        }}
      />
      <SpeakerChanges
        speaker={speaker}
        others={others}
        isMarking={markUnknown.isPending}
        isMerging={isMerging}
        onMark={() => {
          // The button goes once the speaker is unknown, so focus stays in this row.
          markUnknown.mutate(speaker.speaker, {
            onSuccess: () => {
              focusUnlessMoved(headings.heading(speaker.speaker), row.current);
            },
          });
        }}
        onMerge={onMerge}
      />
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

/** A retry removes this notice and its button, so `onRetry` moves focus on first. */
function PeopleFailure({
  people,
  onRetry,
}: {
  readonly people: PeopleChoice;
  readonly onRetry: () => void;
}): ReactNode {
  if (people.status !== "failed") return null;
  return (
    <Notice
      tone="danger"
      action={
        <Button
          size="sm"
          variant="tinted"
          onClick={() => {
            onRetry();
            people.retry();
          }}
        >
          Try again
        </Button>
      }
    >
      People did not load, so speakers cannot be assigned. {people.message}
    </Notice>
  );
}

/**
 * The panel owns the merge: the merged row goes, and its request's callbacks with it. Every merge
 * control is disabled while a merge runs, which drops focus. A merge moves it to the speaker that
 * kept the lines; a failure to the speaker that was to go.
 */
function useMerge(meetingId: string, headings: SpeakerHeadings) {
  const merge = useMergeSpeakers(meetingId);
  const mergeSpeaker = (fromSpeaker: number, intoSpeaker: number) => {
    merge.mutate(
      { fromSpeaker, intoSpeaker },
      {
        onSuccess: () => {
          focusUnlessMoved(headings.heading(intoSpeaker));
        },
        onError: () => {
          focusUnlessMoved(headings.heading(fromSpeaker));
        },
      },
    );
  };
  return { merge, mergeSpeaker };
}

/**
 * Who spoke and for how long: name each diarised speaker, remember a voice, or merge two
 * speakers.
 */
export function SpeakersPanel({ meetingId }: { readonly meetingId: string }) {
  const speakers = useMeetingSpeakers(meetingId);
  const people = usePeopleChoice();
  const headings = useSpeakerHeadings();
  const { merge, mergeSpeaker } = useMerge(meetingId, headings);
  return (
    <AsyncView
      state={asyncState(speakers, (listed) => listed.length === 0)}
      loadingLabel="Reading the speakers"
      empty={{
        title: "No speakers yet",
        children: "They appear here when the recording is split by voice.",
      }}
    >
      {(listed) => {
        const totalMs = listed.reduce((sum, entry) => sum + entry.spoken_ms, 0);
        return (
          <div className="flex max-w-panel flex-col gap-2 pb-6">
            <PeopleFailure
              people={people}
              onRetry={() => {
                // The first speaker's row is where the people are needed.
                const first = listed[0];
                if (first !== undefined) headings.heading(first.speaker)?.focus();
              }}
            />
            {merge.isError ? (
              <p role="alert" className="text-caption text-danger">
                {failureMessage(merge.error)}
              </p>
            ) : null}
            <ul className="flex flex-col">
              {listed.map((speaker) => (
                <SpeakerRow
                  key={speaker.speaker}
                  meetingId={meetingId}
                  speaker={speaker}
                  others={listed.filter((other) => other.speaker !== speaker.speaker)}
                  people={people}
                  totalMs={totalMs}
                  headings={headings}
                  isMerging={merge.isPending}
                  onMerge={(intoSpeaker) => {
                    mergeSpeaker(speaker.speaker, intoSpeaker);
                  }}
                />
              ))}
            </ul>
          </div>
        );
      }}
    </AsyncView>
  );
}
