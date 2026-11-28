// The readiness checklist (decision 109): what lifefs needs before it records, names and
// summarises a call, then what adds more. Each open step's button opens the row whose own control
// fixes it, so Setup never holds a second copy of a fix.
import { Button, Skeleton } from "@lifefs/ui";
import { JobFixButtons } from "../call-job-fixes";
import { callFolderName, jobRowOf, jobsNeedingYou, useCallJobs } from "../call-jobs";
import type { CallJob } from "../gen/bindings";
import { useOpenMain } from "../open-main";
import { useOpenSettings } from "../open-settings";
import { useSetupChecklist } from "../setup/query";
import { type StepReadiness, stepRowStatus } from "../setup/readiness";
import {
  optionalSteps,
  requiredSteps,
  type SetupChecklist,
  type SetupProgress,
  type SetupStep,
} from "../setup/steps";
import type { RowStatus } from "./row-status";
import { PaneHeading, SettingError, SettingList, SettingRow } from "./rows";
import type { ShownTimes } from "../shown-times";
import { useShownTimes } from "../shell/shown-zone";

function stepTitle(step: SetupStep): string {
  switch (step) {
    case "hear_calls":
      return "Let lifefs hear calls";
    case "speech_model":
      return "Download speech recognition";
    case "google":
      return "Connect Google";
    case "notes_ai":
      return "Choose the AI that writes notes";
    case "chrome_extension":
      return "Add the Chrome extension";
    case "huddle_captions":
      return "Slack huddle captions";
  }
}

/** Every Setup row's status, for the pane's Needs you dot: open steps and stuck call jobs. */
export function useSetupStatuses(): RowStatus[] {
  const setup = useSetupChecklist();
  const jobs = useCallJobs().data ?? [];
  const steps =
    setup.state === "read"
      ? [...requiredSteps, ...optionalSteps].map((step) => stepRowStatus(setup.checklist[step]))
      : [];
  return [
    ...steps.filter((status) => status !== undefined),
    ...jobsNeedingYou(jobs).map((): RowStatus => "needs_you"),
  ];
}

function StepRow({
  step,
  readiness,
}: {
  readonly step: SetupStep;
  readonly readiness: StepReadiness;
}) {
  const { openRow, errorMessage } = useOpenSettings();
  return (
    <SettingRow
      title={stepTitle(step)}
      status={stepRowStatus(readiness)}
      subtitle={readiness.reason}
      control={
        readiness.state === "open" ? (
          <Button
            size="sm"
            variant={readiness.status === "needs_you" ? "primary" : "secondary"}
            // Several steps share a label such as Fix, so the name says which step it fixes.
            aria-label={`${readiness.fix.label}: ${stepTitle(step)}`}
            onClick={() => {
              openRow(readiness.fix.row);
            }}
          >
            {readiness.fix.label}
          </Button>
        ) : undefined
      }
      detail={errorMessage === null ? undefined : <SettingError message={errorMessage} />}
    />
  );
}

function progressLine(progress: SetupProgress): string {
  const count = `${String(progress.requiredDone)} of ${String(requiredSteps.length)} required steps done.`;
  if (progress.isComplete) return `${count} lifefs records, names and summarises your calls.`;
  if (progress.isRecordingReady) return `${count} lifefs records calls now.`;
  return `${count} lifefs records calls once the first two are done.`;
}

function callTitle(job: CallJob, times: ShownTimes): string {
  switch (job.started.state) {
    case "known":
      return `Call of ${times.stamp(job.started.at)}`;
    case "unknown":
      return callFolderName(job);
  }
}

/** A call job that needs the owner, with the same buttons its meeting page offers. */
function JobRow({ job }: { readonly job: CallJob }) {
  const times = useShownTimes();
  const row = jobRowOf(job.progress);
  const main = useOpenMain();
  if (row?.group !== "needs_you") return null;
  return (
    <SettingRow
      title={callTitle(job, times)}
      status="needs_you"
      subtitle={row.text}
      control={
        <div className="flex items-start gap-2">
          <Button
            size="sm"
            variant="secondary"
            aria-label={`Open meeting: ${callTitle(job, times)}`}
            onClick={() => {
              main.openCall(callFolderName(job));
            }}
          >
            Open meeting
          </Button>
          <JobFixButtons job={job} fixes={row.fixes} variant="primary" />
        </div>
      }
      detail={main.errorMessage === null ? undefined : <SettingError message={main.errorMessage} />}
    />
  );
}

function JobsNeedingYou() {
  const jobs = jobsNeedingYou(useCallJobs().data ?? []);
  if (jobs.length === 0) return null;
  return (
    <>
      <PaneHeading title="Calls that need you" className="mt-2">
        Their transcription stopped until you act.
      </PaneHeading>
      <SettingList label="Calls that need you">
        {jobs.map((job) => (
          <JobRow key={job.folder} job={job} />
        ))}
      </SettingList>
    </>
  );
}

function Steps({ checklist }: { readonly checklist: SetupChecklist }) {
  return (
    <>
      <SettingList label="Required steps">
        {requiredSteps.map((step) => (
          <StepRow key={step} step={step} readiness={checklist[step]} />
        ))}
      </SettingList>
      <JobsNeedingYou />
      <PaneHeading title="Optional" className="mt-2">
        Each adds more to your notes.
      </PaneHeading>
      <SettingList label="Optional steps">
        {optionalSteps.map((step) => (
          <StepRow key={step} step={step} readiness={checklist[step]} />
        ))}
      </SettingList>
    </>
  );
}

export function SetupPane() {
  const setup = useSetupChecklist();
  switch (setup.state) {
    case "outside_app":
      return (
        <PaneHeading title="Set up lifefs">
          Open Settings in the lifefs app to see what is left to set up.
        </PaneHeading>
      );
    case "failed":
      return (
        <div className="flex flex-col gap-4">
          <PaneHeading title="Set up lifefs" />
          <SettingError message={`The checklist did not load. ${setup.message}`} />
        </div>
      );
    case "loading":
      return (
        <div className="flex flex-col gap-4">
          <PaneHeading title="Set up lifefs" />
          <Skeleton className="h-3 w-72" />
          <Skeleton className="h-56 w-full rounded-md" />
        </div>
      );
    case "read":
      return (
        <div className="flex flex-col gap-4">
          <PaneHeading title="Set up lifefs">
            <span aria-live="polite">{progressLine(setup.progress)}</span>
          </PaneHeading>
          <Steps checklist={setup.checklist} />
        </div>
      );
  }
}
