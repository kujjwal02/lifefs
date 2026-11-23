// The transcription jobs of this Mac. Jobs that need the owner come first, each with what to do
// and a way to queue it again; jobs on their way follow with their step. Done jobs are left out,
// except one whose speakers were skipped because the speaker models did not read.
import { AsyncView, Badge, type BadgeTone, Button } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { istStamp } from "../format";
import {
  type CallJob,
  type CallJobFailure,
  type CallJobProgress,
  type CallJobSpeakers,
  type CallJobStep,
  commands,
} from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const jobsKey = ["desktop", "call-jobs"] as const;
/** A running job reports its window; a slower poll would skip windows. */
const activePollMs = 2000;
/** The host retries a waiting job on its own clock, and the owner may fix the cause elsewhere. */
const waitingPollMs = 10_000;

function failureReason(reason: CallJobFailure): string {
  switch (reason) {
    case "refused":
      return "The server refused the transcript.";
    case "local":
      return "Transcription failed on this Mac.";
    case "model_not_installed":
      return "Speech recognition is not installed. Install it above.";
    case "retries_spent":
      return "It failed after every retry.";
    case "drive_needs_consent":
      return "Google Drive needs your consent. Reconnect Google Drive, then try again.";
    case "models_unreadable":
      return "The models folder could not be read. Install the models again above, then try again.";
  }
}

function stepText(step: CallJobStep): string {
  switch (step.name) {
    case "repair":
      return "Repairing the recording";
    case "transcribe":
      return `Transcribing part ${String(step.window + 1)} of ${String(step.windows)}`;
    case "finalize":
      return "Writing the call video";
    case "diarize":
      return "Telling the speakers apart";
    case "archive":
      return "Copying to Google Drive";
  }
}

/** Where a job stands in the list. `null` leaves it out. */
type JobRow =
  | {
      readonly group: "needs_you";
      readonly text: string;
      readonly canRequeue: boolean;
    }
  | {
      readonly group: "on_its_way";
      readonly text: string;
      readonly tone: BadgeTone;
    }
  | null;

function rowOf(progress: CallJobProgress): JobRow {
  switch (progress.state) {
    case "awaiting_owner":
      return {
        group: "needs_you",
        // The host words the instruction once, for this row and the notification alike.
        text: progress.instruction,
        canRequeue: true,
      };
    case "failed":
      return {
        group: "needs_you",
        text: failureReason(progress.reason),
        canRequeue: true,
      };
    case "unreadable":
      return {
        group: "needs_you",
        text: "A newer lifefs wrote this job. Update lifefs to run it.",
        canRequeue: false,
      };
    case "running":
      return {
        group: "on_its_way",
        text: stepText(progress.step),
        tone: "neutral",
      };
    case "queued":
      return { group: "on_its_way", text: "Queued", tone: "neutral" };
    case "waiting_retry":
      return {
        group: "on_its_way",
        text: "Waiting to try again",
        tone: "warning",
      };
    case "done":
      return doneRowOf(progress.speakers);
  }
}

/** A done job shows only when the owner can fix what it skipped. */
function doneRowOf(speakers: CallJobSpeakers): JobRow {
  switch (speakers.outcome) {
    case "skipped_models_unreadable":
      // The host runs the job again once the models read, so Try again has nothing to do.
      return { group: "needs_you", text: speakers.instruction, canRequeue: false };
    case "diarized":
    case "skipped_models_not_installed":
    case "skipped_media_gone":
      return null;
  }
}

/** How often the list is read again while the job is in this state. `false` reads it once. */
function pollMs(progress: CallJobProgress): number | false {
  switch (progress.state) {
    case "running":
    case "queued":
      return activePollMs;
    case "waiting_retry":
    case "awaiting_owner":
      return waitingPollMs;
    case "done":
      // The host runs this job again once the models read; the row must then go.
      return progress.speakers.outcome === "skipped_models_unreadable" ? waitingPollMs : false;
    case "failed":
    case "unreadable":
      return false;
  }
}

/** The fastest poll any job asks for. */
function listPollMs(jobs: readonly CallJob[] | undefined): number | false {
  const intervals = (jobs ?? []).map((job) => pollMs(job.progress)).filter((ms) => ms !== false);
  return intervals.length === 0 ? false : Math.min(...intervals);
}

/** The call and when it started. The folder holds the start; an older folder name does not. */
function JobTitle({ job }: { readonly job: CallJob }) {
  return (
    <span className="font-mono text-caption">
      {job.call_key}
      {job.started.state === "known" ? (
        <span className="tabular-nums"> · {istStamp(job.started.at)}</span>
      ) : null}
    </span>
  );
}

function NeedsYouRows({ jobs }: { readonly jobs: readonly CallJob[] }) {
  const client = useQueryClient();
  const requeue = useMutation({
    mutationFn: (folder: string) => commands.requeueCallJob(folder),
    onSuccess: () => client.invalidateQueries({ queryKey: jobsKey }),
  });
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Transcriptions that need you">
        {jobs.map((job) => {
          const row = rowOf(job.progress);
          if (row?.group !== "needs_you") return null;
          return (
            <SettingRow
              key={job.folder}
              title={<JobTitle job={job} />}
              subtitle={
                // The row truncates subtitles; what the owner must do has to stay whole.
                <span className="whitespace-normal">
                  {row.text} <span className="tabular-nums">Since {istStamp(job.updated_at)}</span>
                </span>
              }
              control={
                row.canRequeue ? (
                  <Button
                    size="sm"
                    variant="tinted"
                    aria-label={`Try again: ${job.call_key}`}
                    isPending={requeue.isPending && requeue.variables === job.folder}
                    onClick={() => {
                      requeue.mutate(job.folder);
                    }}
                  >
                    Try again
                  </Button>
                ) : undefined
              }
            />
          );
        })}
      </SettingList>
      <SettingError message={requeue.isError ? failureMessage(requeue.error) : null} />
    </div>
  );
}

function OnItsWayRows({ jobs }: { readonly jobs: readonly CallJob[] }) {
  return (
    <SettingList label="Transcriptions on their way">
      {jobs.map((job) => {
        const row = rowOf(job.progress);
        if (row?.group !== "on_its_way") return null;
        return (
          <SettingRow
            key={job.folder}
            title={<JobTitle job={job} />}
            subtitle={<span className="tabular-nums">Since {istStamp(job.updated_at)}</span>}
            control={<Badge tone={row.tone}>{row.text}</Badge>}
          />
        );
      })}
    </SettingList>
  );
}

function inGroup(jobs: readonly CallJob[], group: "needs_you" | "on_its_way"): CallJob[] {
  return jobs.filter((job) => rowOf(job.progress)?.group === group);
}

function JobGroups({ jobs }: { readonly jobs: readonly CallJob[] }) {
  const needsYou = inGroup(jobs, "needs_you");
  const onItsWay = inGroup(jobs, "on_its_way");
  return (
    <div className="flex flex-col gap-3">
      {needsYou.length === 0 ? null : <NeedsYouRows jobs={needsYou} />}
      {onItsWay.length === 0 ? null : <OnItsWayRows jobs={onItsWay} />}
    </div>
  );
}

export function TranscriptionJobs() {
  const jobs = useQuery({
    queryKey: jobsKey,
    queryFn: () => commands.listCallJobs(),
    refetchInterval: (query) => listPollMs(query.state.data),
  });
  return (
    <div className="flex flex-col gap-3">
      <PaneHeading title="Transcriptions">
        A job queued again skips the steps it already finished.
      </PaneHeading>
      <AsyncView
        state={asyncState(jobs, (listed) => listed.every((job) => rowOf(job.progress) === null))}
        loadingLabel="Reading the transcription jobs"
        empty={{ title: "No transcription needs you" }}
      >
        {(listed) => <JobGroups jobs={listed} />}
      </AsyncView>
    </div>
  );
}
