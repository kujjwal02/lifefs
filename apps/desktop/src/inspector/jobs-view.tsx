import { AsyncView, Page } from "@lifefs/ui";
import { useJobs } from "../server/inspector-queries";
import type { JobState, JobView } from "../server/inspector-schema";
import { asyncState } from "../server/queries";
import { JobTransitions } from "./job-detail";
import { JobsTable } from "./jobs-table";
import { jobStateWord } from "./labels";

export function jobsTitle(state: JobState | null): string {
  return state === null ? "All jobs" : `${jobStateWord(state)} jobs`;
}

export function JobsView({
  state,
  selectedJob,
  onSelectJob,
  onRetry,
  isRetrying,
}: {
  readonly state: JobState | null;
  readonly selectedJob: JobView | null;
  readonly onSelectJob: (jobId: number) => void;
  readonly onRetry: (job: JobView) => void;
  readonly isRetrying: boolean;
}) {
  const jobs = useJobs(state);
  return (
    <Page
      width="full"
      title={jobsTitle(state)}
      aside={jobs.data === undefined ? undefined : String(jobs.data.length)}
    >
      <AsyncView
        state={asyncState(jobs, (value) => value.length === 0)}
        loadingLabel="Loading jobs"
        empty={{
          title: state === null ? "No jobs yet" : `No ${jobStateWord(state).toLowerCase()} jobs`,
          children: "A call that ends queues its jobs here.",
        }}
      >
        {(rows) => (
          <JobsTable
            jobs={rows}
            selectedJobId={selectedJob?.id ?? null}
            onSelect={onSelectJob}
            onRetry={onRetry}
            isRetrying={isRetrying}
          />
        )}
      </AsyncView>
      {selectedJob === null ? null : <JobTransitions job={selectedJob} />}
    </Page>
  );
}
