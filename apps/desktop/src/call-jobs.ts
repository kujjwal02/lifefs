// The transcription jobs of this Mac, as each meeting's page and the Setup checklist show them.
// A job that needs the owner says what to do and, when it can, offers Try again; a job on its
// way says its step. Done jobs are left out, except one whose speakers were skipped because the
// speaker models did not read.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import {
  type CallJob,
  type CallJobFailure,
  type CallJobProgress,
  type CallJobSpeakers,
  type CallJobStep,
  commands,
  type SettingsRow,
} from "./gen/bindings";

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
      return "Speech recognition is not installed. Install it in Settings, Recording.";
    case "retries_spent":
      return "It failed after every retry.";
    case "drive_needs_consent":
      return "Google Drive needs your consent. Reconnect Google Drive, then try again.";
    case "models_unreadable":
      return "The models folder could not be read. Install the models again in Settings, Recording, then try again.";
  }
}

function stepText(step: CallJobStep): string {
  switch (step.name) {
    case "repair":
      return "Repairing the recording";
    case "clean_mic":
      return "Removing echo and noise from your audio";
    case "transcribe":
      return `Transcribing part ${String(step.window + 1)} of ${String(step.windows)}`;
    case "finalize":
      return "Writing the call video";
    case "diarize":
      return "Telling the speakers apart";
    case "archive":
      return "Copying to Google Drive";
    case "spoken_language":
      return "Checking the spoken language";
  }
}

/** A button that fixes a job: queue it again, or open the Settings row that holds the cause. */
export type JobFix =
  | { readonly kind: "requeue" }
  | { readonly kind: "open_row"; readonly row: SettingsRow; readonly label: string };
type OpenRowFix = Extract<JobFix, { kind: "open_row" }>;

const requeueFix: JobFix = { kind: "requeue" };
const installModelsFix: OpenRowFix = { kind: "open_row", row: "speech-model", label: "Install" };

/** The buttons of a job that failed, in the order they help. */
function failureFixes(reason: CallJobFailure): readonly [JobFix, ...JobFix[]] {
  switch (reason) {
    case "refused":
    case "local":
    case "retries_spent":
    case "drive_needs_consent":
      return [requeueFix];
    case "model_not_installed":
    case "models_unreadable":
      return [installModelsFix, requeueFix];
  }
}

/** Where a job stands. `null` leaves it out. */
export type JobRow =
  | {
      readonly group: "needs_you";
      readonly text: string;
      /** At least one: a Needs you row always has a button that fixes it. */
      readonly fixes: readonly [JobFix, ...JobFix[]];
    }
  | {
      readonly group: "on_its_way";
      readonly text: string;
      readonly isWaiting: boolean;
    }
  /** Nothing the owner can do here: the job waits on a lifefs update. */
  | { readonly group: "off"; readonly text: string }
  | null;

export function jobRowOf(progress: CallJobProgress): JobRow {
  switch (progress.state) {
    case "awaiting_owner":
      return {
        group: "needs_you",
        // The host words the instruction once, for this row and the notification alike.
        text: progress.instruction,
        fixes: [requeueFix],
      };
    case "failed":
      return {
        group: "needs_you",
        text: failureReason(progress.reason),
        fixes: failureFixes(progress.reason),
      };
    case "unreadable":
      // lifefs has no in-app updater yet, so no button could fix this: it is Off, not Needs you.
      return { group: "off", text: "A newer lifefs wrote this job. Update lifefs to run it." };
    case "running":
      return {
        group: "on_its_way",
        text: stepText(progress.step),
        isWaiting: false,
      };
    case "queued":
      return { group: "on_its_way", text: "Queued", isWaiting: false };
    case "waiting_retry":
      return {
        group: "on_its_way",
        text: "Waiting to try again",
        isWaiting: true,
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
      return {
        group: "needs_you",
        text: speakers.instruction,
        fixes: [{ ...installModelsFix, label: "Install again" }],
      };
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

/** Every job on this Mac, read again as fast as the busiest job asks. Only the app has jobs. */
export function useCallJobs() {
  return useQuery({
    queryKey: jobsKey,
    queryFn: () => commands.listCallJobs(),
    refetchInterval: (query) => listPollMs(query.state.data),
    enabled: isTauri(),
  });
}

/** The jobs that need the owner, for Setup's Needs you rows. */
export function jobsNeedingYou(jobs: readonly CallJob[]): CallJob[] {
  return jobs.filter((job) => jobRowOf(job.progress)?.group === "needs_you");
}

/** A job names its call folder by path; a meeting names the folder alone. */
export function callFolderName(job: CallJob): string {
  return job.folder.split("/").at(-1) ?? job.folder;
}

/** The jobs of one call. */
export function jobsOfCall(jobs: readonly CallJob[], folderName: string): CallJob[] {
  return jobs.filter((job) => callFolderName(job) === folderName);
}

/** Queues a job again by its folder; the job list rereads after. */
export function useRequeueCallJob() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (folder: string) => commands.requeueCallJob(folder),
    onSuccess: () => client.invalidateQueries({ queryKey: jobsKey }),
  });
}
