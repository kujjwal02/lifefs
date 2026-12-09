// The popup's call facts (start, last caption, caption source, tab video) and the call's last
// problems. Times and kinds only: no caption text reaches the popup.
// Rows from meeting-capture `extension/popup/popup.html:9-46` and `popup.js:67-96` at 9ea7e3a.
import { zoneLabel } from "@lifefs/ui";
import type { CallStatus } from "../shared/native-messages";
import type { CaptionProblem, TabStatus } from "../shared/tab-messages";
import type { ErrorKind, ErrorRecord } from "../shared/worker-state";
import type { TabVideo } from "./popup-state";
import { clockLabel, rowClockLabel, sinceLabel } from "./time-labels";

type InCall = Extract<TabStatus, { kind: "in_call" }>;

const SHOWN_PROBLEMS = 5;

function sourceLabel(captions: InCall["captions"]): string {
  switch (captions.kind) {
    case "waiting":
      return "None yet";
    case "capturing":
      switch (captions.source) {
        case "channel":
          return "Meet data channel";
        case "dom":
          return "Caption box on the page";
      }
  }
}

function videoLabel(video: TabVideo): string {
  switch (video) {
    case "starting":
      return "Starting";
    case "recording":
      return "Recording this tab";
    case "failed":
      return "Could not record this tab";
    case "needs_click":
      return "Click the lifefs icon to record";
    case "off":
      return "Off";
  }
}

function captionProblemLabel(problem: CaptionProblem): string {
  switch (problem) {
    case "no_captions":
      return "No captions. Turn captions on in Meet.";
    case "captions_refused":
      return "Meet refused captions for this call.";
    case "frames_failing":
      return "lifefs could not read the captions.";
  }
}

function faultLabel(kind: ErrorKind): string {
  switch (kind) {
    case "native_connect_failed":
      return "The desktop app did not start.";
    case "native_port_closed":
      return "The desktop app connection closed.";
    case "app_unavailable":
      return "The desktop app was not available.";
    case "native_protocol_mismatch":
      return "The desktop app and the extension are on different versions.";
    case "event_rejected":
      return "The desktop app refused a line.";
    case "session_book_invalid":
      return "The extension reset its call list.";
    case "storage_write_failed":
      return "The extension could not store a line.";
    case "seq_gap":
      return "Lines were lost before the extension stored them.";
    case "event_oversized":
      return "The extension dropped a line too large to send.";
    case "time_zone_unknown":
      return "Chrome does not know the app's time zone, so times show in UTC.";
  }
}

function Fact({ label, value }: { readonly label: string; readonly value: string }) {
  return (
    <>
      <dt className="text-muted">{label}</dt>
      <dd className="tabular-nums text-ink">{value}</dd>
    </>
  );
}

interface FactsProps {
  readonly call: InCall;
  readonly video: TabVideo;
  readonly nowMs: number;
  readonly timeZone: string;
}

export function CallFacts({ call, video, nowMs, timeZone }: FactsProps) {
  const lastCaption =
    call.last_caption_ms === null ? "None yet" : `${sinceLabel(call.last_caption_ms, nowMs)} ago`;
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-body" aria-label="Call facts">
      <Fact label="Started" value={clockLabel(call.started_ms, timeZone)} />
      <Fact label="Last caption" value={lastCaption} />
      <Fact label="Caption source" value={sourceLabel(call.captions)} />
      <Fact label="Video" value={videoLabel(video)} />
    </dl>
  );
}

interface Problem {
  readonly atMs: number;
  readonly text: string;
}

/** `text` with its first letter upper case: the detectors' texts are lower case, for use inside
 * a sentence. */
export function sentenceOf(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** The app's problem codes that name the same fault as a tab's caption problem. The app's
 * detectors see the tab's fault too, so its row replaces the tab's. */
function appCodesOf(problem: CaptionProblem): readonly string[] {
  switch (problem) {
    case "no_captions":
      return ["captions_off", "no_captions"];
    case "captions_refused":
      return ["meet_captions_unavailable"];
    case "frames_failing":
      return ["caption_parse_failures"];
  }
}

/** The call's caption problems and the worker's faults since the call began, newest first, with
 * each problem once. */
function problemsOf(
  call: InCall,
  appCall: CallStatus | undefined,
  errors: readonly ErrorRecord[],
): Problem[] {
  const appRecords = appCall?.problems ?? [];
  const appCodes = new Set(appRecords.map((record) => record.reason));
  const caption = call.caption_problems
    .filter((record) => !appCodesOf(record.problem).some((code) => appCodes.has(code)))
    .map((record) => ({ atMs: record.at_ms, text: captionProblemLabel(record.problem) }));
  const faults = errors
    .filter((fault) => fault.at_ms >= call.started_ms)
    .map((fault) => ({ atMs: fault.at_ms, text: faultLabel(fault.kind) }));
  // The app's current problem already shows under its badge, so its newest row would repeat it.
  const newestApp = appRecords.at(-1);
  const shownAbove =
    appCall?.state === "problem" && newestApp?.reason === appCall.reason ? newestApp : undefined;
  const app = appRecords
    .filter((record) => record !== shownAbove)
    .map((record) => ({ atMs: Date.parse(record.at), text: `${sentenceOf(record.reason_text)}.` }));
  return [...caption, ...app, ...faults].sort((a, b) => b.atMs - a.atMs).slice(0, SHOWN_PROBLEMS);
}

interface ProblemsProps {
  readonly call: InCall;
  readonly appCall: CallStatus | undefined;
  readonly errors: readonly ErrorRecord[];
  readonly timeZone: string;
}

export function LastProblems({ call, appCall, errors, timeZone }: ProblemsProps) {
  const problems = problemsOf(call, appCall, errors);
  const newest = problems[0];
  if (newest === undefined) return null;
  // The zone once in the heading keeps each row's time short in the 360 px popup.
  const zone = zoneLabel(timeZone, newest.atMs);
  return (
    <section className="flex flex-col gap-1.5" aria-labelledby="last-problems">
      <h2 id="last-problems" className="text-caption text-muted">
        Last problems <span className="font-mono tabular-nums">· {zone}</span>
      </h2>
      <ul className="flex flex-col gap-1 text-caption text-ink">
        {problems.map((problem) => (
          <li key={`${String(problem.atMs)}-${problem.text}`} className="flex gap-2">
            <span className="shrink-0 font-mono tabular-nums text-muted">
              {rowClockLabel(problem.atMs, timeZone, zone)}
            </span>
            <span>{problem.text}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
