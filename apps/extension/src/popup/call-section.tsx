// The popup's call section: its state, line counts, facts and last problems.
import { LiveBadge } from "./live-badge";
import { isRefused, type TabStatus } from "../shared/tab-messages";
import type { CallStatus } from "../shared/native-messages";
import type { ErrorRecord } from "../shared/worker-state";
import { currentProblemText } from "../shared/app-call-problem";
import { CallFacts, LastProblems, sentenceOf } from "./call-facts";
import type { PopupView, TabVideo } from "./popup-state";
import { sinceLabel } from "./time-labels";

type InCall = Extract<TabStatus, { kind: "in_call" }>;

interface CaptureLineProps {
  readonly call: InCall;
  readonly appProblem: string | undefined;
  readonly nowMs: number;
}

function CaptureLine({ call, appProblem, nowMs }: CaptureLineProps) {
  switch (call.capture) {
    case "stopped":
      return <LiveBadge tone="neutral">Recording stopped</LiveBadge>;
    case "declined":
      return (
        <div className="flex flex-col gap-1.5">
          <LiveBadge tone="neutral">Not recorded</LiveBadge>
          <p className="text-caption text-muted">Meet was paused when this call started.</p>
        </div>
      );
    case "unjudged":
      return (
        <div className="flex flex-col gap-1.5">
          <LiveBadge tone="neutral">Not recorded</LiveBadge>
          <p className="text-caption text-muted">
            lifefs missed the start of this call. Rejoin to record the rest.
          </p>
        </div>
      );
    case "capturing":
      break;
  }
  const captions = call.captions;
  switch (captions.kind) {
    case "capturing":
      // The app sees what a tab cannot, so its problem replaces this badge.
      if (appProblem !== undefined) return null;
      return (
        <p className="flex items-center gap-2 text-body text-muted">
          <LiveBadge tone="recording">Recording captions</LiveBadge>
          <span>{sinceLabel(call.started_ms, nowMs)}</span>
        </p>
      );
    case "waiting":
      return (
        <div className="flex flex-col gap-1.5">
          <p className="flex items-center gap-2 text-body text-muted">
            <LiveBadge tone="warning">Waiting for captions</LiveBadge>
            {captions.presses > 0 && (
              <span>
                press {captions.presses} of {captions.max_presses}
              </span>
            )}
          </p>
          {captions.presses > 0 && (
            <p className="text-caption text-muted">
              Meet has not sent captions for {sinceLabel(captions.waiting_since_ms, nowMs)}. lifefs
              pressed the captions button again.
            </p>
          )}
        </div>
      );
  }
}

function Count({ label, value }: { readonly label: string; readonly value: number }) {
  return (
    <div className="flex flex-col gap-0.5 rounded-md bg-subtle px-2.5 py-2">
      <dt className="text-caption text-muted">{label}</dt>
      <dd className="text-title tabular-nums text-ink">{value}</dd>
    </div>
  );
}

// What the app's caption detector says is wrong: it sees the extension link and the Meet page,
// which a tab cannot. Its state covers captions only, and audio and tab video keep recording, so
// the badge names the captions. It takes the place of the recording badge, so it keeps its time.
function AppProblem({
  problemText,
  call,
  nowMs,
}: {
  readonly problemText: string | undefined;
  readonly call: InCall;
  readonly nowMs: number;
}) {
  if (problemText === undefined) return null;
  return (
    <div className="flex flex-col gap-1.5">
      <p className="flex items-center gap-2 text-body text-muted">
        <LiveBadge tone="warning">Captions problem</LiveBadge>
        <span>{sinceLabel(call.started_ms, nowMs)}</span>
      </p>
      <p className="text-caption text-muted">{sentenceOf(problemText)}.</p>
    </div>
  );
}

interface DetailsProps {
  readonly call: InCall;
  readonly appCall: CallStatus | undefined;
  readonly video: TabVideo;
  readonly errors: readonly ErrorRecord[];
  readonly nowMs: number;
  readonly timeZone: string;
}

function CallDetails({ call, appCall, video, errors, nowMs, timeZone }: DetailsProps) {
  const appProblem = currentProblemText(appCall);
  return (
    <>
      <section className="flex flex-col gap-2" aria-label="Call">
        <h2 className="truncate text-title text-ink">{call.title || "Untitled call"}</h2>
        <p className="font-mono text-caption text-muted">meet.google.com/{call.meeting_code}</p>
        <CaptureLine call={call} appProblem={appProblem} nowMs={nowMs} />
        <AppProblem problemText={appProblem} call={call} nowMs={nowMs} />
      </section>
      {!isRefused(call.capture) && (
        <>
          <dl className="grid grid-cols-3 gap-2" aria-label="Recorded so far">
            <Count label="Caption lines" value={call.caption_lines} />
            <Count label="Chat" value={call.chat_lines} />
            <Count label="People" value={call.people} />
          </dl>
          <CallFacts call={call} video={video} nowMs={nowMs} timeZone={timeZone} />
          <LastProblems call={call} appCall={appCall} errors={errors} timeZone={timeZone} />
        </>
      )}
    </>
  );
}

/** The call part of the popup, from one read of `view`; relative times count from its read. */
export function CallSection({ view }: { readonly view: PopupView }) {
  const { tab, video, appCall, errors, timeZone } = view;
  const nowMs = view.readAtMs;
  switch (tab.kind) {
    case "loading":
      return <p className="text-body text-muted">Reading this tab…</p>;
    case "not_meet":
      return <p className="text-body text-muted">Open a Google Meet call to record it.</p>;
    case "no_answer":
      return (
        <p className="text-body text-muted">
          This Meet tab opened before the extension loaded. Reload the tab to record its call.
        </p>
      );
    case "meet":
      return tab.status.kind === "in_call" ? (
        <CallDetails
          call={tab.status}
          appCall={appCall}
          video={video}
          errors={errors}
          nowMs={nowMs}
          timeZone={timeZone}
        />
      ) : (
        <p className="text-body text-muted">
          No call in this tab yet. lifefs starts when you join.
        </p>
      );
  }
}
