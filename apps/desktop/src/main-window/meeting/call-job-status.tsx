// This call's transcription job on this Mac, above its tabs: the step it is on, or what the owner
// must do, with a button that fixes it. Nothing shows once the job is done.
import { Badge, Notice } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { JobFixButtons } from "../../call-job-fixes";
import { jobRowOf, jobsOfCall, useCallJobs } from "../../call-jobs";
import { useShownTimes } from "../../shell/shown-zone";
import type { CallJob } from "../../gen/bindings";

function JobLine({ job }: { readonly job: CallJob }) {
  const times = useShownTimes();
  const row = jobRowOf(job.progress);
  if (row === null) return null;
  switch (row.group) {
    case "on_its_way":
      return (
        <div className="flex items-center gap-2 text-caption text-muted">
          <Badge tone={row.isWaiting ? "warning" : "working"}>{row.text}</Badge>
          <span className="tabular-nums">Since {times.stamp(job.updated_at)}</span>
        </div>
      );
    case "needs_you":
      return (
        <Notice
          tone="neutral"
          action={<JobFixButtons job={job} fixes={row.fixes} variant="tinted" />}
        >
          <span className="font-medium text-ink">Transcription needs you.</span> {row.text}
        </Notice>
      );
    case "off":
      return <p className="text-caption text-muted">{row.text}</p>;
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
