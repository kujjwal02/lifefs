// The popup's call section and its line counts.
import { LiveBadge } from "./live-badge";
import { isRefused, type TabStatus } from "../shared/tab-messages";
import type { TabView } from "./popup-state";

type InCall = Extract<TabStatus, { kind: "in_call" }>;

export function sinceLabel(fromMs: number, nowMs: number): string {
  const seconds = Math.max(0, Math.round((nowMs - fromMs) / 1000));
  if (seconds < 60) return `${String(seconds)} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${String(minutes)} min`;
  return `${String(Math.floor(minutes / 60))} h ${String(minutes % 60)} min`;
}

function CaptureLine({ call, nowMs }: { readonly call: InCall; readonly nowMs: number }) {
  switch (call.capture) {
    case "stopped":
      return <LiveBadge tone="neutral">Capture stopped</LiveBadge>;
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
      return (
        <p className="flex items-center gap-2 text-body text-muted">
          <LiveBadge tone="recording">Capturing captions</LiveBadge>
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

function CallDetails({ call, nowMs }: { readonly call: InCall; readonly nowMs: number }) {
  return (
    <>
      <section className="flex flex-col gap-2" aria-label="Call">
        <h2 className="truncate text-title text-ink">{call.title || "Untitled call"}</h2>
        <p className="font-mono text-caption text-muted">meet.google.com/{call.meeting_code}</p>
        <CaptureLine call={call} nowMs={nowMs} />
      </section>
      {!isRefused(call.capture) && (
        <dl className="grid grid-cols-3 gap-2" aria-label="Captured so far">
          <Count label="Caption lines" value={call.caption_lines} />
          <Count label="Chat" value={call.chat_lines} />
          <Count label="People" value={call.people} />
        </dl>
      )}
    </>
  );
}

export function CallSection({ tab, nowMs }: { readonly tab: TabView; readonly nowMs: number }) {
  switch (tab.kind) {
    case "loading":
      return <p className="text-body text-muted">Reading this tab…</p>;
    case "not_meet":
      return <p className="text-body text-muted">Open a Google Meet call to capture it.</p>;
    case "no_answer":
      return (
        <p className="text-body text-muted">
          This Meet tab opened before the extension loaded. Reload the tab to capture its call.
        </p>
      );
    case "meet":
      return tab.status.kind === "in_call" ? (
        <CallDetails call={tab.status} nowMs={nowMs} />
      ) : (
        <p className="text-body text-muted">
          No call in this tab yet. lifefs starts when you join.
        </p>
      );
  }
}
