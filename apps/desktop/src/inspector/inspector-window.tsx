import { AsyncView, Empty, Page } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { events } from "../gen/bindings";
import { useInspectorCalls, useJobs } from "../server/inspector-queries";
import type { InspectorCall, JobState, JobView } from "../server/inspector-schema";
import { asyncState, useRetryJob } from "../server/queries";
import { ActionBar } from "./actions";
import { CallView, useCallJobs } from "./call-view";
import { EventStream } from "./event-stream";
import { JobsView } from "./jobs-view";
import { type Selection, Sidebar } from "./sidebar";

/** A job number from the URL or an event. Anything else is no job. */
function parseJobId(text: string | null): number | null {
  if (text === null || !/^\d+$/.test(text)) return null;
  const id = Number(text);
  return Number.isSafeInteger(id) ? id : null;
}

/** Follows the tray's requests to show a job while the window is already open. */
function useRequestedJob(initial: string | null): [number | null, (id: number | null) => void] {
  const [jobId, setJobId] = useState(() => parseJobId(initial));
  useEffect(() => {
    if (!isTauri()) return undefined;
    const stop = events.showInspectorJob.listen(({ payload }) => {
      setJobId(parseJobId(payload.job_id));
    });
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  return [jobId, setJobId];
}

function defaultSelection(calls: readonly InspectorCall[]): Selection {
  const first = calls[0];
  return first === undefined ? { view: "events" } : { view: "call", callId: first.call.id };
}

/** The selected job when it has failed; only a failed job takes a retry. */
function failedOrNull(job: JobView | null): JobView | null {
  return job?.state === "failed" ? job : null;
}

type Retry = ReturnType<typeof useRetryJob>;

interface JobPickProps {
  readonly selectedJobId: number | null;
  readonly onSelectJob: (jobId: number) => void;
  readonly retry: Retry;
}

function retryHandler(retry: Retry) {
  return (job: JobView) => {
    retry.mutate(String(job.id));
  };
}

function CallPane({
  entry,
  selectedJobId,
  onSelectJob,
  retry,
}: JobPickProps & { readonly entry: InspectorCall }) {
  const jobs = useCallJobs(entry);
  const selectedJob =
    jobs.find((job) => job.id === selectedJobId) ??
    jobs.find((job) => job.state === "failed") ??
    null;
  return (
    <>
      <div className="min-h-0 flex-1">
        <CallView
          entry={entry}
          jobs={jobs}
          selectedJob={selectedJob}
          onSelectJob={onSelectJob}
          onRetry={retryHandler(retry)}
          isRetrying={retry.isPending}
        />
      </div>
      <ActionBar
        journeySubject={entry.call.id}
        failedJob={failedOrNull(selectedJob)}
        retry={retry}
      />
    </>
  );
}

function JobsPane({
  state,
  selectedJob,
  onSelectJob,
  retry,
}: Omit<JobPickProps, "selectedJobId"> & {
  readonly state: JobState | null;
  readonly selectedJob: JobView | null;
}) {
  return (
    <>
      <div className="min-h-0 flex-1">
        <JobsView
          state={state}
          selectedJob={selectedJob}
          onSelectJob={onSelectJob}
          onRetry={retryHandler(retry)}
          isRetrying={retry.isPending}
        />
      </div>
      <ActionBar
        journeySubject={selectedJob?.meeting_id ?? null}
        failedJob={failedOrNull(selectedJob)}
        retry={retry}
      />
    </>
  );
}

function EventsPane({ retry }: { readonly retry: Retry }) {
  return (
    <>
      <div className="min-h-0 flex-1">
        <Page
          width="full"
          title="Live stream"
          description="Every call and job transition, newest first."
        >
          <EventStream />
        </Page>
      </div>
      <ActionBar journeySubject={null} failedJob={null} retry={retry} />
    </>
  );
}

/**
 * What the sidebar and the main pane show. A failed-job notification wins over the default view
 * and selects its job, until the user picks another view.
 */
function useSelection(calls: readonly InspectorCall[], initialJobId: string | null) {
  const [requestedJobId] = useRequestedJob(initialJobId);
  const [chosen, setChosen] = useState<Selection | null>(null);
  const [pickedJobId, setPickedJobId] = useState<number | null>(null);
  const isRequested = chosen === null && requestedJobId !== null;
  const selection: Selection =
    chosen ?? (isRequested ? { view: "jobs", state: null } : defaultSelection(calls));
  return {
    selection,
    jobId: isRequested ? requestedJobId : pickedJobId,
    pickJob: setPickedJobId,
    choose: (next: Selection) => {
      setChosen(next);
      setPickedJobId(null);
    },
  };
}

/** The dev inspector: calls, jobs and the live stream, from the server API only. */
export function InspectorWindow({ initialJobId }: { readonly initialJobId: string | null }) {
  const calls = useInspectorCalls();
  const allJobs = useJobs(null);
  const retry = useRetryJob();
  const callList = calls.data ?? [];
  const jobList = allJobs.data ?? [];
  const { selection, jobId, pickJob, choose } = useSelection(callList, initialJobId);
  const selectedJob = jobList.find((job) => job.id === jobId) ?? null;
  const currentCall =
    selection.view === "call"
      ? callList.find((entry) => entry.call.id === selection.callId)
      : undefined;
  return (
    <div className="flex h-dvh overflow-hidden bg-ground text-body text-ink">
      <Sidebar calls={callList} jobs={jobList} selection={selection} onSelect={choose} />
      <main className="flex min-w-0 flex-1 flex-col">
        {calls.isError && calls.data === undefined ? (
          <Page width="full" title="Dev inspector">
            <AsyncView
              state={asyncState(calls, () => false)}
              loadingLabel="Loading the inspector"
              empty={{ title: "Nothing to show" }}
            >
              {() => null}
            </AsyncView>
          </Page>
        ) : null}
        {currentCall === undefined ? null : (
          <CallPane entry={currentCall} selectedJobId={jobId} onSelectJob={pickJob} retry={retry} />
        )}
        {selection.view === "call" && currentCall === undefined && !calls.isError ? (
          <Page width="full" title="Call not found">
            <Empty title="This call is no longer listed">Pick another call in the sidebar.</Empty>
          </Page>
        ) : null}
        {selection.view === "jobs" ? (
          <JobsPane
            state={selection.state}
            selectedJob={selectedJob}
            onSelectJob={pickJob}
            retry={retry}
          />
        ) : null}
        {selection.view === "events" ? <EventsPane retry={retry} /> : null}
      </main>
    </div>
  );
}
