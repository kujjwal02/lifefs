// Failed transcription jobs on this Mac, each with a way to queue it again. Jobs that run or wait
// need nothing from the owner, so only failed ones are listed.
import { AsyncView, Button } from "@lifefs/ui";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { istStamp } from "../format";
import { type CallJob, type CallJobFailure, commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";

const jobsKey = ["desktop", "call-jobs"] as const;

function failureReason(reason: CallJobFailure): string {
  switch (reason) {
    case "refused":
      return "The server refused the transcript.";
    case "local":
      return "Transcription failed on this Mac.";
    case "model_not_installed":
      return "The speech model was not installed.";
    case "retries_spent":
      return "It failed after every retry.";
  }
}

type FailedJob = CallJob & { readonly progress: { state: "failed"; reason: CallJobFailure } };

function failedJobs(jobs: readonly CallJob[]): FailedJob[] {
  return jobs.filter((job): job is FailedJob => job.progress.state === "failed");
}

function FailedJobRows({ jobs }: { readonly jobs: readonly FailedJob[] }) {
  const client = useQueryClient();
  const requeue = useMutation({
    mutationFn: (folder: string) => commands.requeueCallJob(folder),
    onSuccess: () => client.invalidateQueries({ queryKey: jobsKey }),
  });
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Failed transcription jobs">
        {jobs.map((job) => (
          <SettingRow
            key={job.call_key}
            title={<span className="font-mono text-caption">{job.folder}</span>}
            subtitle={`${failureReason(job.progress.reason)} ${istStamp(job.updated_at)}`}
            control={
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
            }
          />
        ))}
      </SettingList>
      <SettingError message={requeue.isError ? failureMessage(requeue.error) : null} />
    </div>
  );
}

export function TranscriptionJobs() {
  const failed = useQuery({
    queryKey: jobsKey,
    queryFn: () => commands.listCallJobs(),
    select: failedJobs,
  });
  return (
    <div className="flex flex-col gap-3">
      <PaneHeading title="Failed transcriptions">
        A job queued again skips the steps it already finished.
      </PaneHeading>
      <AsyncView
        state={asyncState(failed, (listed) => listed.length === 0)}
        loadingLabel="Reading the transcription jobs"
        empty={{ title: "No failed transcriptions" }}
      >
        {(listed) => <FailedJobRows jobs={listed} />}
      </AsyncView>
    </div>
  );
}
