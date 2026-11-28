import { type AsyncState, AsyncView, Segmented } from "@lifefs/ui";
import type { UseQueryResult } from "@tanstack/react-query";
import { useState } from "react";
import { useShownTimes } from "../shell/shown-zone";
import { useZoneHeading } from "./zone-heading";
import {
  useCallTransitionLists,
  useInspectorCalls,
  useJobs,
  useJobTransitionLists,
} from "../server/inspector-queries";
import { failureMessage } from "../server/api";
import { callStateWord, causeWord, jobKindWord, jobStateWord } from "./labels";

/** Calls and jobs whose transitions feed the stream: the ones that changed most recently. */
const FEED_CALLS = 15;
const FEED_JOBS = 40;
const FEED_LINES = 150;

type Subject = "call" | "job";
type SubjectFilter = "all" | Subject;

interface FeedLine {
  readonly key: string;
  readonly at: string;
  readonly subject: Subject;
  readonly label: string;
  readonly from: string;
  readonly to: string;
  readonly cause: string;
}

/** Every transition of the recently changed calls and jobs, newest first. */
function useFeed() {
  const calls = useInspectorCalls();
  const jobs = useJobs(null);
  const feedCalls = (calls.data ?? []).slice(0, FEED_CALLS);
  const feedJobs = (jobs.data ?? []).slice(0, FEED_JOBS);
  const callLists = useCallTransitionLists(feedCalls);
  const jobLists = useJobTransitionLists(feedJobs);
  const fromCalls = feedCalls.flatMap(({ call }, index) =>
    (callLists[index]?.data ?? []).map(
      (step): FeedLine => ({
        key: `call-${call.id}-${step.at}-${step.to}`,
        at: step.at,
        subject: "call",
        label: call.title ?? `${call.source} call`,
        from: callStateWord(step.from),
        to: callStateWord(step.to),
        cause: step.cause,
      }),
    ),
  );
  const fromJobs = feedJobs.flatMap((job, index) =>
    (jobLists[index]?.data ?? []).map(
      (step): FeedLine => ({
        key: `job-${String(job.id)}-${step.at}-${step.to}`,
        at: step.at,
        subject: "job",
        label: `${jobKindWord(job.kind)} #${String(job.id)}`,
        from: jobStateWord(step.from),
        to: jobStateWord(step.to),
        cause: step.cause,
      }),
    ),
  );
  const lines = [...fromCalls, ...fromJobs]
    .toSorted((first, second) => Date.parse(second.at) - Date.parse(first.at))
    .slice(0, FEED_LINES);
  return { calls, jobs, lines };
}

function FeedRow({ line, isFresh }: { readonly line: FeedLine; readonly isFresh: boolean }) {
  const times = useShownTimes();
  const zone = useZoneHeading();
  return (
    <li className="grid grid-cols-[1rem_5.5rem_3rem_minmax(0,12rem)_minmax(0,14rem)_minmax(0,1fr)] items-baseline gap-3 border-b border-line py-1 font-mono text-caption">
      <span aria-hidden={!isFresh} className="flex justify-center">
        {isFresh ? (
          <>
            <span className="size-1.5 rounded-full bg-accent" />
            <span className="sr-only">New since you opened the inspector</span>
          </>
        ) : null}
      </span>
      <time dateTime={line.at} className="text-muted">
        {times.secondsUnder(line.at, zone)}
      </time>
      <span className="text-muted">{line.subject === "call" ? "Call" : "Job"}</span>
      <span className="truncate font-sans text-body">{line.label}</span>
      <span>
        {line.from} → {line.to}
      </span>
      <span className="truncate text-muted">{causeWord(line.cause)}</span>
    </li>
  );
}

/**
 * Every call and job transition as it happens. It polls: each list refetches every 2 s and a
 * transition list is fetched again only when its row's `updated_at` moves. The server has no
 * push channel yet, and 2 s is below what a person can follow on a call lasting minutes.
 */
function feedState(
  calls: UseQueryResult,
  jobs: UseQueryResult,
  lines: readonly FeedLine[],
): AsyncState<readonly FeedLine[]> {
  const failed = calls.isError ? calls : jobs.isError ? jobs : null;
  if (failed !== null) {
    return {
      status: "error",
      message: failureMessage(failed.error),
      retry: () => void failed.refetch(),
    };
  }
  if (calls.isPending || jobs.isPending) return { status: "loading" };
  return lines.length === 0 ? { status: "empty" } : { status: "ready", value: lines };
}

/**
 * Every call and job transition as it happens. It polls: each list refetches every 2 s and a
 * transition list is fetched again only when its row's `updated_at` moves. The server has no
 * push channel yet, and 2 s is below what a person can follow on a call lasting minutes.
 */
export function EventStream() {
  const { calls, jobs, lines } = useFeed();
  const [opened] = useState(() => Date.now());
  const [filter, setFilter] = useState<SubjectFilter>("all");
  const shown = lines.filter((line) => filter === "all" || line.subject === filter);
  return (
    <div className="flex flex-col gap-3">
      <Segmented
        label="Show"
        value={filter}
        options={[
          { value: "all", label: "All" },
          { value: "call", label: "Calls" },
          { value: "job", label: "Jobs" },
        ]}
        onValueChange={setFilter}
      />
      <AsyncView
        state={feedState(calls, jobs, shown)}
        loadingLabel="Loading events"
        empty={{
          title: "No transitions yet",
          children: "A call or job that moves shows up here within 2 seconds.",
        }}
      >
        {(rows) => (
          <ol role="log" aria-label="Live stream" className="flex flex-col">
            {rows.map((line) => (
              <FeedRow key={line.key} line={line} isFresh={Date.parse(line.at) > opened} />
            ))}
          </ol>
        )}
      </AsyncView>
    </div>
  );
}
