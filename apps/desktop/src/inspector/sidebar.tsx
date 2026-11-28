import { Badge, cn } from "@lifefs/ui";
import { IconActivity, IconListDetails } from "@tabler/icons-react";
import type { ReactNode } from "react";
import type { InspectorCall, JobState, JobView } from "../server/inspector-schema";
import { useShownTimes } from "../shell/shown-zone";
import { callLook, jobStateWord } from "./labels";
import { useZoneHeading } from "./zone-heading";

export type Selection =
  | { readonly view: "call"; readonly callId: string }
  | { readonly view: "jobs"; readonly state: JobState | null }
  | { readonly view: "events" };

/** The job states the sidebar counts. Others are one click away under All jobs. */
const COUNTED_STATES: readonly JobState[] = ["failed", "waiting_retry", "leased", "queued"];

function isSame(first: Selection, second: Selection): boolean {
  switch (first.view) {
    case "call":
      return second.view === "call" && second.callId === first.callId;
    case "jobs":
      return second.view === "jobs" && second.state === first.state;
    case "events":
      return second.view === "events";
  }
}

function Heading({ children }: { readonly children: ReactNode }) {
  return (
    <h2 className="px-2 pt-3 pb-1 text-caption font-semibold tracking-[0.04em] text-muted uppercase">
      {children}
    </h2>
  );
}

function Item({
  isCurrent,
  onClick,
  children,
}: {
  readonly isCurrent: boolean;
  readonly onClick: () => void;
  readonly children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-current={isCurrent ? "page" : undefined}
      onClick={onClick}
      className={cn(
        "flex min-h-8 w-full items-center gap-2 rounded-sm px-2 text-left text-muted transition-colors duration-(--duration-press) hover:bg-tint-strong hover:text-ink",
        isCurrent &&
          "bg-accent-soft font-semibold text-accent hover:bg-accent-soft hover:text-accent",
      )}
    >
      {children}
    </button>
  );
}

interface SectionProps {
  readonly selection: Selection;
  readonly onSelect: (selection: Selection) => void;
}

function CallItems({
  calls,
  selection,
  onSelect,
}: SectionProps & { readonly calls: readonly InspectorCall[] }) {
  const times = useShownTimes();
  const zone = useZoneHeading();
  if (calls.length === 0) return <p className="px-2 py-1 text-caption text-muted">No calls yet</p>;
  return calls.map(({ call }) => {
    const next: Selection = { view: "call", callId: call.id };
    const look = callLook(call.status.state);
    return (
      <Item
        key={call.id}
        isCurrent={isSame(selection, next)}
        onClick={() => {
          onSelect(next);
        }}
      >
        <span
          className="min-w-0 flex-1 truncate"
          title={`${call.title ?? "Call"} · ${call.source}`}
        >
          {call.title ?? `${call.source} call`}
          <span className="font-normal text-muted"> · {call.source}</span>
        </span>
        <span className="font-mono text-caption font-normal tabular-nums">
          {times.hourMinuteUnder(call.started_at, zone)}
        </span>
        <Badge tone={look.tone}>{look.word}</Badge>
      </Item>
    );
  });
}

function JobItems({
  jobs,
  selection,
  onSelect,
}: SectionProps & { readonly jobs: readonly JobView[] }) {
  const countOf = (state: JobState) => jobs.filter((job) => job.state === state).length;
  const all: Selection = { view: "jobs", state: null };
  return (
    <>
      {COUNTED_STATES.map((state) => {
        const next: Selection = { view: "jobs", state };
        return (
          <Item
            key={state}
            isCurrent={isSame(selection, next)}
            onClick={() => {
              onSelect(next);
            }}
          >
            <span className="flex-1">{jobStateWord(state)}</span>
            <span className="font-mono text-caption tabular-nums">{countOf(state)}</span>
          </Item>
        );
      })}
      <Item
        isCurrent={isSame(selection, all)}
        onClick={() => {
          onSelect(all);
        }}
      >
        <IconListDetails size={16} aria-hidden />
        <span className="flex-1">All jobs</span>
        <span className="font-mono text-caption tabular-nums">{jobs.length}</span>
      </Item>
    </>
  );
}

/** The inspector's one statement of its zone. */
function ZoneNote() {
  const zone = useZoneHeading();
  return <p className="mt-auto px-2 pt-3 font-mono text-caption text-muted">Times in {zone}</p>;
}

export function Sidebar({
  calls,
  jobs,
  selection,
  onSelect,
}: SectionProps & {
  readonly calls: readonly InspectorCall[];
  readonly jobs: readonly JobView[];
}) {
  return (
    <nav
      aria-label="Inspector"
      className="flex w-60 shrink-0 flex-col overflow-y-auto border-r border-line bg-subtle/60 px-2 pb-3"
    >
      <Heading>Calls</Heading>
      <div className="flex max-h-64 flex-col overflow-y-auto" role="group" aria-label="Calls">
        <CallItems calls={calls} selection={selection} onSelect={onSelect} />
      </div>
      <Heading>Jobs</Heading>
      <JobItems jobs={jobs} selection={selection} onSelect={onSelect} />
      <Heading>Events</Heading>
      <Item
        isCurrent={selection.view === "events"}
        onClick={() => {
          onSelect({ view: "events" });
        }}
      >
        <IconActivity size={16} aria-hidden />
        Live stream
      </Item>
      <ZoneNote />
    </nav>
  );
}
