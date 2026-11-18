import { Button, cn, Skeleton } from "@lifefs/ui";
import type { UseQueryResult } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { failureMessage } from "../server/api";

/** One block of the popover with its heading. */
export function TraySection({
  title,
  children,
  className,
}: {
  readonly title: string;
  readonly children: ReactNode;
  readonly className?: string;
}) {
  return (
    <section
      aria-label={title}
      className={cn("flex flex-col gap-1 border-b border-line px-3 pt-2.5 pb-2", className)}
    >
      <h2 className="text-caption font-semibold tracking-[0.04em] text-muted uppercase">{title}</h2>
      {children}
    </section>
  );
}

/** Name on the left, state on the right. The name truncates first. */
export function TrayRow({
  name,
  state,
  className,
}: {
  readonly name: ReactNode;
  readonly state: ReactNode;
  readonly className?: string;
}) {
  return (
    <div className={cn("flex min-h-7 items-center justify-between gap-3", className)}>
      <span className="min-w-0 flex-1 truncate">{name}</span>
      <span className="flex shrink-0 items-center gap-1.5">{state}</span>
    </div>
  );
}

/** Placeholder rows while a section loads. */
export function TraySkeleton({ rows, label }: { readonly rows: number; readonly label: string }) {
  return (
    <div role="status" aria-label={label} className="flex flex-col">
      {Array.from({ length: rows }, (_, row) => (
        <div key={row} className="flex min-h-7 items-center justify-between gap-3">
          <Skeleton className={cn("h-3", row % 2 === 0 ? "w-36" : "w-28")} />
          <Skeleton className="h-3 w-16" />
        </div>
      ))}
    </div>
  );
}

/** One quiet line for a section with nothing to show. */
export function TrayQuiet({ children }: { readonly children: ReactNode }) {
  return <p className="min-h-7 py-1 text-muted">{children}</p>;
}

/** One section's read failed while the server still answers the others. */
export function TrayReadError({ query }: { readonly query: UseQueryResult }) {
  if (!query.isError) return null;
  return (
    <div role="alert" className="flex min-h-7 items-center justify-between gap-2 py-1">
      <p className="text-muted">{failureMessage(query.error)}</p>
      <Button size="sm" variant="ghost" onClick={() => void query.refetch()}>
        Try again
      </Button>
    </div>
  );
}
