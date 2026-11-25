// This call's transcription job on this Mac, above its tabs: the step it is on, or what the owner
// must do, with Try again when a requeue can help. Nothing shows once the job is done.
import { Badge, Button, Notice } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { jobRowOf, jobsOfCall, useCallJobs, useRequeueCallJob } from "../../call-jobs";
import { istStamp } from "../../format";
import type { CallJob } from "../../gen/bindings";
import { failureMessage } from "../../server/api";

function JobLine({ job }: { readonly job: CallJob }) {
  const requeue = useRequeueCallJob();
  const row = jobRowOf(job.progress);
  if (row === null) return null;
  switch (row.group) {
    case "on_its_way":
      return (
        <div className="flex items-center gap-2 text-caption text-muted">
          <Badge tone={row.isWaiting ? "warning" : "working"}>{row.text}</Badge>
          <span className="tabular-nums">Since {istStamp(job.updated_at)}</span>
        </div>
      );
    case "needs_you":
      return (
        <Notice
          tone={requeue.isError ? "danger" : "neutral"}
          action={
            row.canRequeue ? (
              <Button
                size="sm"
                variant="tinted"
                isPending={requeue.isPending}
                onClick={() => {
                  requeue.mutate(job.folder);
                }}
              >
                Try again
              </Button>
            ) : undefined
          }
        >
          <span className="font-medium text-ink">Transcription needs you.</span> {row.text}{" "}
          {requeue.isError ? failureMessage(requeue.error) : null}
        </Notice>
      );
  }
}

/** Shows only in the app, which runs the jobs, and only for a meeting with a call folder. */
export function CallJobStatus({ folderName }: { readonly folderName: string | null }) {
  const jobs = useCallJobs();
  if (!isTauri() || folderName === null || jobs.data === undefined) return null;
  const ofCall = jobsOfCall(jobs.data, folderName);
  if (ofCall.length === 0) return null;
  return (
    <div className="flex flex-col gap-2">
      {ofCall.map((job) => (
        <JobLine key={job.folder} job={job} />
      ))}
    </div>
  );
}
