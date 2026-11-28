import { Button, cn } from "@lifefs/ui";
import { IconRefresh } from "@tabler/icons-react";
import { useShownTimes } from "../shell/shown-zone";
import type { JobView } from "../server/inspector-schema";
import { JobStateBadge, jobKindWord } from "./labels";
import { useZoneHeading } from "./zone-heading";

/** The job's last change, under the zone the header states. */
function UpdatedCell({ updatedAt }: { readonly updatedAt: string }) {
  const times = useShownTimes();
  const zone = useZoneHeading();
  return (
    <td className="py-1 pr-3 font-mono text-caption text-muted">
      <time dateTime={updatedAt}>{times.secondsUnder(updatedAt, zone)}</time>
    </td>
  );
}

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
      <UpdatedCell updatedAt={job.updated_at} />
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

const COLUMNS = [
  { title: "Job", className: "pr-3" },
  { title: "State", className: "pr-3" },
  { title: "Tries", className: "pr-3 text-right" },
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
  const zone = useZoneHeading();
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
              {column.title}
            </th>
          ))}
          <th scope="col" className="py-1.5 pr-3 font-medium">
            Updated <span className="font-mono">({zone})</span>
          </th>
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
