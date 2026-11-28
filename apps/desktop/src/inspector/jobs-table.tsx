import { Button, cn } from "@lifefs/ui";
import { IconRefresh } from "@tabler/icons-react";
import { useShownTimes } from "../shell/shown-zone";
import type { JobView } from "../server/inspector-schema";
import { JobStateBadge, jobKindWord } from "./labels";

function JobRow({
  job,
  isSelected,
  onSelect,
  onRetry,
  isRetrying,
}: {
  readonly job: JobView;
  readonly isSelected: boolean;
  readonly onSelect: (jobId: number) => void;
  readonly onRetry: (job: JobView) => void;
  readonly isRetrying: boolean;
}) {
  const times = useShownTimes();
  return (
    <tr
      aria-current={isSelected ? "true" : undefined}
      className={cn(
        "border-b border-line transition-colors duration-(--duration-press)",
        isSelected ? "bg-accent-soft" : "hover:bg-tint",
      )}
    >
      <th scope="row" className="py-1 pr-3 text-left font-normal">
        <button
          type="button"
          onClick={() => {
            onSelect(job.id);
          }}
          aria-label={`Show transitions of job ${String(job.id)}, ${jobKindWord(job.kind)}`}
          className="flex min-h-7 w-full items-baseline gap-2 rounded-sm text-left"
        >
          <span>{jobKindWord(job.kind)}</span>
          <span className="font-mono text-caption text-muted">#{job.id}</span>
        </button>
      </th>
      <td className="py-1 pr-3">
        <JobStateBadge job={job} />
      </td>
      <td className="py-1 pr-3 text-right font-mono tabular-nums">{job.attempts}</td>
      <td className="py-1 pr-3 font-mono text-caption text-muted">
        <time dateTime={job.updated_at}>{times.seconds(job.updated_at)}</time>
      </td>
      <td className="py-1 text-right">
        {job.state === "failed" ? (
          <Button
            size="sm"
            isPending={isRetrying}
            onClick={() => {
              onRetry(job);
            }}
            aria-label={`Retry job ${String(job.id)}`}
          >
            <IconRefresh aria-hidden />
            Retry
          </Button>
        ) : null}
      </td>
    </tr>
  );
}

// A time column names the zone its times are in.
const COLUMNS = [
  { title: "Job", className: "pr-3", isTime: false },
  { title: "State", className: "pr-3", isTime: false },
  { title: "Tries", className: "pr-3 text-right", isTime: false },
  { title: "Updated", className: "pr-3", isTime: true },
] as const;

export function JobsTable({
  jobs,
  selectedJobId,
  onSelect,
  onRetry,
  isRetrying,
}: {
  readonly jobs: readonly JobView[];
  readonly selectedJobId: number | null;
  readonly onSelect: (jobId: number) => void;
  readonly onRetry: (job: JobView) => void;
  readonly isRetrying: boolean;
}) {
  const times = useShownTimes();
  return (
    <table className="w-full border-collapse text-body">
      <caption className="sr-only">Jobs</caption>
      <thead>
        <tr className="border-b border-line text-left text-caption text-muted">
          {COLUMNS.map((column) => (
            <th
              key={column.title}
              scope="col"
              className={cn("py-1.5 font-medium", column.className)}
            >
              {column.isTime ? `${column.title} (${times.timeZone})` : column.title}
            </th>
          ))}
          <th scope="col" className="w-24 py-1.5 font-medium">
            <span className="sr-only">Actions</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {jobs.map((job) => (
          <JobRow
            key={job.id}
            job={job}
            isSelected={job.id === selectedJobId}
            onSelect={onSelect}
            onRetry={onRetry}
            isRetrying={isRetrying}
          />
        ))}
      </tbody>
    </table>
  );
}
