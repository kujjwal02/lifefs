// The transcription jobs of this Mac. Jobs that need the owner come first, each with what to do
// and a way to queue it again; jobs on their way follow with their step. Done jobs are left out.
import { AsyncView, Badge, type BadgeTone, Button } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { istStamp } from "../format";
import {
  type CallJob,
  type CallJobFailure,
  type CallJobOwnerAction,
  type CallJobProgress,
  type CallJobStep,
  commands,
} from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const jobsKey = ["desktop", "call-jobs"] as const;
/** A running job reports its window; a slower poll would skip windows. */
const activePollMs = 2000;

function failureReason(reason: CallJobFailure): string {
  switch (reason) {
    case "refused":
      return "The server refused the transcript.";
    case "local":
      return "Transcription failed on this Mac.";
    case "model_not_installed":
      return "The speech model is not installed. Install it above.";
    case "retries_spent":
      return "It failed after every retry.";
    case "drive_needs_consent":
      return "Google Drive needs your consent. Sign in to Google again.";
  }
}

function ownerActionText(action: CallJobOwnerAction): string {
  switch (action) {
    case "pair_device":
      return "Pair this Mac with the server.";
    case "set_server_key":
      return "Set the Deepgram key on the server.";
    case "fix_settings_file":
      return "The settings file does not read. Choose the call language again.";
    case "install_multilingual_model":
      return "This language needs the speech model. Install it above, then reopen lifefs.";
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
        text: ownerActionText(progress.action),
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
      return null;
  }
}

function isActive(progress: CallJobProgress): boolean {
  switch (progress.state) {
    case "running":
    case "queued":
      return true;
    case "waiting_retry":
    case "awaiting_owner":
    case "failed":
    case "unreadable":
    case "done":
      return false;
  }
}

/** The call folder's own name: the path up to it is the same for every job. */
function folderName(folder: string): string {
  return folder.split("/").at(-1) ?? folder;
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
              title={<span className="font-mono text-caption">{folderName(job.folder)}</span>}
              subtitle={
                // The row truncates subtitles; what the owner must do has to stay whole.
                <span className="whitespace-normal">
                  {row.text} <span className="tabular-nums">{istStamp(job.updated_at)}</span>
                </span>
              }
              control={
                row.canRequeue ? (
                  <Button
                    size="sm"
                    variant="tinted"
                    disabled={requeue.isPending}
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
            title={<span className="font-mono text-caption">{folderName(job.folder)}</span>}
            subtitle={<span className="tabular-nums">{istStamp(job.updated_at)}</span>}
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
    refetchInterval: (query) =>
      query.state.data?.some((job) => isActive(job.progress)) === true ? activePollMs : false,
  });
  return (
    <div className="flex flex-col gap-3">
      <PaneHeading title="Transcriptions">
        A job queued again skips the steps it already finished.
      </PaneHeading>
      <AsyncView
        state={asyncState(jobs, (listed) => listed.every((job) => rowOf(job.progress) === null))}
        loadingLabel="Reading the transcription jobs"
        empty={{ title: "Every call is transcribed" }}
      >
        {(listed) => <JobGroups jobs={listed} />}
      </AsyncView>
    </div>
  );
}
