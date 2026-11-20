import type { ReactNode } from "react";
import { cn } from "./cn";

export interface RowListProps {
  /** The accessible name of the list, such as "Meetings, Today". */
  readonly label: string;
  /** `li` rows. Hairlines fall between them. */
  readonly children: ReactNode;
  readonly className?: string;
}

/** A bordered group of rows with hairlines between them. */
export function RowList({ label, children, className }: RowListProps) {
  return (
    <ul
      aria-label={label}
      className={cn(
        "flex flex-col divide-y divide-line overflow-hidden rounded-md border border-line bg-surface",
        className,
      )}
    >
      {children}
    </ul>
  );
}

export interface NoticeProps {
  /** One or two sentences: what is so, and what to do if anything. */
  readonly children: ReactNode;
  /** `danger` is a failure the owner should see now; it is announced as an alert. */
  readonly tone?: "neutral" | "danger";
  /** One control, such as "Try again". */
  readonly action?: ReactNode;
  readonly className?: string;
}

/** A quiet framed line that says why something is not here, or what failed. */
export function Notice({ children, tone = "neutral", action, className }: NoticeProps) {
  return (
    <div
      role={tone === "danger" ? "alert" : undefined}
      className={cn(
        "flex items-center gap-3 rounded-md border border-line bg-subtle/60 px-3 py-2 text-caption",
        tone === "danger" ? "text-danger" : "text-muted",
        className,
      )}
    >
      <p className="min-w-0 flex-1">{children}</p>
      {action === undefined ? null : <span className="shrink-0">{action}</span>}
    </div>
  );
}
