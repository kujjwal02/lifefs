import { Badge, Page, Section } from "@lifefs/ui";
import { useShownTimes } from "../shell/shown-zone";
import { useCallTransitionLists, useJobs } from "../server/inspector-queries";
import type { InspectorCall, JobView } from "../server/inspector-schema";
import { JobTransitions } from "./job-detail";
import { JobsTable } from "./jobs-table";
import { callLook, callStateWord } from "./labels";
import { LifecycleStrip, TransitionList } from "./transitions";

/** The call's own job rows, or none while its meeting does not exist yet. */
export function useCallJobs(entry: InspectorCall): readonly JobView[] {
  const jobs = useJobs(null);
  if (entry.meetingId === null) return [];
  return (jobs.data ?? []).filter((job) => job.meeting_id === entry.meetingId);
}

function CallJobs({
  entry,
  jobs,
  selectedJob,
  onSelectJob,
  onRetry,
  isRetrying,
}: {
  readonly entry: InspectorCall;
  readonly jobs: readonly JobView[];
  readonly selectedJob: JobView | null;
  readonly onSelectJob: (jobId: number) => void;
  readonly onRetry: (job: JobView) => void;
  readonly isRetrying: boolean;
}) {
  const meeting = entry.meetingId;
  return (
    <Section title="Jobs" aside={meeting === null ? undefined : `meeting ${meeting.slice(0, 8)}`}>
      {jobs.length === 0 ? (
        <p className="text-body text-muted">
          {meeting === null
            ? "The call is still open. Its jobs start when it ends."
            : "This meeting has no jobs."}
        </p>
      ) : (
        <JobsTable
          jobs={jobs}
          selectedJobId={selectedJob?.id ?? null}
          onSelect={onSelectJob}
          onRetry={onRetry}
          isRetrying={isRetrying}
        />
      )}
    </Section>
  );
}

export function CallView({
  entry,
  ...jobProps
}: {
  readonly entry: InspectorCall;
  readonly jobs: readonly JobView[];
  readonly selectedJob: JobView | null;
  readonly onSelectJob: (jobId: number) => void;
  readonly onRetry: (job: JobView) => void;
  readonly isRetrying: boolean;
}) {
  const times = useShownTimes();
  const { call } = entry;
  const [list] = useCallTransitionLists([entry]);
  const rows = list?.data ?? [];
  const look = callLook(call.status.state);
  return (
    <Page
      width="full"
      title={call.title ?? `${call.source} call`}
      aside={
        <span className="inline-flex items-center gap-2">
          <Badge tone={look.tone}>
            {call.status.state === "ended" ? `Ended · ${call.status.reason}` : look.word}
          </Badge>
          <span className="font-mono text-caption">{call.id}</span>
        </span>
      }
      description={`${call.source} · ${String(call.observation_count)} lines · started ${times.stamp(call.started_at)}`}
    >
      <Section title="Call lifecycle">
        <LifecycleStrip rows={rows} wordOf={callStateWord} />
        <TransitionList rows={rows} wordOf={callStateWord} label="Call transitions" />
      </Section>
      <CallJobs entry={entry} {...jobProps} />
      {jobProps.selectedJob === null ? null : <JobTransitions job={jobProps.selectedJob} />}
    </Page>
  );
}
