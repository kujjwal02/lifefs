import { cn } from "@lifefs/ui";
import type { ReactNode } from "react";
import type { RowStatus } from "./row-status";
import { StatusBadge } from "./status-badge";

/** A pane's heading and the one sentence under it. */
export function PaneHeading({
  title,
  children,
  className,
}: {
  readonly title: string;
  readonly children?: ReactNode;
  readonly className?: string;
}) {
  return (
    <div className={cn("flex flex-col gap-0.5", className)}>
      <h2 className="text-title font-semibold">{title}</h2>
      {children === undefined ? null : <p className="text-muted">{children}</p>}
    </div>
  );
}

/** A bordered group of setting rows with hairlines between them. */
export function SettingList({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactNode;
}) {
  return (
    <div
      role="group"
      aria-label={label}
      className="flex flex-col divide-y divide-line rounded-md border border-line bg-surface"
    >
      {children}
    </div>
  );
}

/** The title with its status badge after it, when the row has a status. */
function RowTitle({
  title,
  status,
}: {
  readonly title: ReactNode;
  readonly status?: RowStatus | undefined;
}) {
  if (status === undefined) return <span className="font-medium">{title}</span>;
  return (
    <span className="flex flex-wrap items-center gap-x-2 gap-y-1 font-medium">
      {title}
      <StatusBadge status={status} />
    </span>
  );
}

export interface SettingRowProps {
  readonly title: ReactNode;
  /** One or two sentences. Wraps, so a reason or an error is never cut. */
  readonly subtitle?: ReactNode;
  /** The row's state. A `needs_you` row also needs a subtitle that says why and a control that fixes it. */
  readonly status?: RowStatus | undefined;
  readonly control?: ReactNode;
  /** Full-width content under the row, such as the steps a fix takes. */
  readonly detail?: ReactNode;
}

/** Title, status and subtitle on the left, the control on the right, any detail below. */
export function SettingRow({ title, subtitle, status, control, detail }: SettingRowProps) {
  return (
    <div className="flex flex-col gap-2 px-3 py-2.5">
      <div className="flex min-h-7 items-center justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <RowTitle title={title} status={status} />
          {subtitle === undefined ? null : (
            <span className="text-caption text-pretty text-muted">{subtitle}</span>
          )}
        </div>
        {control === undefined ? null : (
          <div className="flex shrink-0 items-center gap-2">{control}</div>
        )}
      </div>
      {detail === undefined ? null : detail}
    </div>
  );
}

/**
 * A macOS permission or other need of the feature row above it, indented under that row so the
 * two read as one feature.
 */
export function RequirementRow({
  title,
  subtitle,
  status,
  control,
}: {
  readonly title: ReactNode;
  readonly subtitle?: ReactNode;
  readonly status: RowStatus;
  readonly control?: ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-1.5 pr-3 pl-7 text-caption">
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="font-medium text-ink">{title}</span>
          <StatusBadge status={status} />
        </span>
        {subtitle === undefined ? null : <span className="text-pretty text-muted">{subtitle}</span>}
      </div>
      {control === undefined ? null : (
        <div className="flex shrink-0 items-center gap-2">{control}</div>
      )}
    </div>
  );
}

/** Wraps a full-row control, such as `Switch`, in the row's padding. */
export function SettingCell({ children }: { readonly children: ReactNode }) {
  return <div className="px-3 py-2.5">{children}</div>;
}

/** A failed save or read, shown under the group it belongs to. Give it an `id` when a control
 * names it in `aria-describedby`, so the control stays marked after the alert is spoken. */
export function SettingError({
  message,
  id,
}: {
  readonly message: string | null;
  readonly id?: string;
}) {
  if (message === null) return null;
  return (
    <p id={id} role="alert" className="text-caption text-danger">
      {message}
    </p>
  );
}
