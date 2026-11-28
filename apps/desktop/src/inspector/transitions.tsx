import { cn } from "@lifefs/ui";
import { IconArrowRight } from "@tabler/icons-react";
import { useShownTimes } from "../shell/shown-zone";
import { useZoneHeading } from "./zone-heading";
import { causeWord } from "./labels";

export interface TransitionRow<State extends string> {
  readonly at: string;
  readonly from: State;
  readonly to: State;
  readonly cause: string;
}

/**
 * The path a lifecycle took: each state it entered, in order, the current one marked. A strip is
 * `Detected → Recording → Ended` read from the transition rows, oldest first.
 */
export function LifecycleStrip<State extends string>({
  rows,
  wordOf,
}: {
  readonly rows: readonly TransitionRow<State>[];
  readonly wordOf: (state: State) => string;
}) {
  const first = rows[0];
  if (first === undefined) return null;
  const path = [first.from, ...rows.map((row) => row.to)];
  return (
    <ol aria-label="Lifecycle" className="flex flex-wrap items-center gap-1.5">
      {path.map((state, index) => {
        const isCurrent = index === path.length - 1;
        return (
          // The path can repeat a state (Recording, Paused, Recording), so the index is the key.
          // biome-ignore lint/suspicious/noArrayIndexKey: a path position is its identity
          <li key={index} className="flex items-center gap-1.5">
            {index === 0 ? null : <IconArrowRight size={12} aria-hidden className="text-muted" />}
            <span
              aria-current={isCurrent ? "step" : undefined}
              className={cn(
                "rounded-sm px-2 py-0.5 text-caption",
                isCurrent
                  ? "bg-accent-soft font-semibold text-accent"
                  : "bg-tint-strong text-muted-strong",
              )}
            >
              {wordOf(state)}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

/** One line per transition: time, from to, cause. Oldest first, as the server lists them. */
export function TransitionList<State extends string>({
  rows,
  wordOf,
  label,
}: {
  readonly rows: readonly TransitionRow<State>[];
  readonly wordOf: (state: State) => string;
  readonly label: string;
}) {
  const times = useShownTimes();
  const zone = useZoneHeading();
  if (rows.length === 0) {
    return <p className="text-body text-muted">No transitions yet. The job has not moved.</p>;
  }
  return (
    <ol aria-label={label} className="flex flex-col font-mono text-caption">
      {rows.map((row) => (
        <li
          key={`${row.at}-${row.from}-${row.to}`}
          className="grid grid-cols-[5.5rem_minmax(0,14rem)_minmax(0,1fr)] gap-3 py-0.5"
        >
          <time dateTime={row.at} className="text-muted">
            {times.secondsUnder(row.at, zone)}
          </time>
          <span>
            {wordOf(row.from)} → {wordOf(row.to)}
          </span>
          <span className="truncate text-muted">{causeWord(row.cause)}</span>
        </li>
      ))}
    </ol>
  );
}
