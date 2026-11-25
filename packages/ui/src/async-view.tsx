import { IconAlertTriangle, IconRefresh } from "@tabler/icons-react";
import { motion } from "motion/react";
import type { ReactNode } from "react";
import { Button } from "./button";
import { cn } from "./cn";
import { presets } from "./motion";
import { Skeleton } from "./status";

/** Every async view is in exactly one of these states. */
export type AsyncState<T> =
  | { readonly status: "loading" }
  | { readonly status: "empty" }
  | {
      readonly status: "error";
      /** The user message: what failed and what to try. */
      readonly message: string;
      /** The telemetry reference id, shown so a report can quote it. */
      readonly referenceId?: string;
      readonly retry?: () => void;
    }
  | { readonly status: "ready"; readonly value: T };

/** The state of a read that always has a value once it loads, so it is never empty. */
export type FilledAsyncState<T> = Exclude<AsyncState<T>, { readonly status: "empty" }>;

export interface EmptyProps {
  readonly title: ReactNode;
  /** Why it is empty and what fills it. */
  readonly children?: ReactNode;
  /** The one action that fills it, such as "Connect a calendar". */
  readonly action?: ReactNode;
  readonly icon?: ReactNode;
  readonly className?: string;
}

/** An empty state that says what will appear here and how to get it. */
export function Empty({ title, children, action, icon, className }: EmptyProps) {
  return (
    <div className={cn("flex flex-col items-start gap-2 py-10", className)}>
      {icon === undefined ? null : <span className="mb-1 text-muted [&_svg]:size-5">{icon}</span>}
      <h2 className="text-title">{title}</h2>
      {children === undefined ? null : (
        <p className="max-w-[56ch] text-body text-muted">{children}</p>
      )}
      {action === undefined ? null : <div className="mt-2 flex items-center gap-2">{action}</div>}
    </div>
  );
}

type FailureProps = Omit<Extract<AsyncState<never>, { status: "error" }>, "status">;

function Failure({ message, referenceId, retry }: FailureProps) {
  return (
    <div
      role="alert"
      className="flex items-start gap-3 rounded-lg border border-line bg-surface p-4"
    >
      <IconAlertTriangle size={18} aria-hidden className="mt-px shrink-0 text-danger" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <p className="text-body font-medium text-ink">This did not load</p>
        <p className="text-body text-muted">{message}</p>
        {referenceId === undefined ? null : (
          <p className="text-caption text-muted">
            Reference <code className="select-all">{referenceId}</code>
          </p>
        )}
      </div>
      {retry === undefined ? null : (
        <Button size="sm" onClick={retry}>
          <IconRefresh aria-hidden />
          Try again
        </Button>
      )}
    </div>
  );
}

/** Placeholder rows shaped like a list. */
function ListSkeleton({ rows }: { rows: number }) {
  return (
    <div className="flex flex-col">
      {Array.from({ length: rows }, (_, row) => (
        <div key={row} aria-hidden className="flex items-center gap-4 border-b border-line py-3">
          <Skeleton className="h-3.5 w-12" />
          <span className="flex min-w-0 flex-1 flex-col gap-2">
            <Skeleton className={cn("h-3.5", row % 2 === 0 ? "w-2/3" : "w-1/2")} />
            <Skeleton className="h-3 w-1/3" />
          </span>
        </div>
      ))}
    </div>
  );
}

/** A state that can be empty needs `empty`; a filled one takes none, since it would never show. */
export type AsyncViewProps<T> = {
  /** Read by screen readers while loading, such as "Loading meetings". */
  readonly loadingLabel: string;
  /** A custom placeholder. The default is four list rows. */
  readonly loading?: ReactNode;
  /**
   * The ready view takes the parent's full height. Set it when the children size themselves
   * with `h-full`, such as a page whose panes scroll on their own.
   */
  readonly fillsHeight?: boolean;
  readonly children: (value: T) => ReactNode;
} & (
  | { readonly state: AsyncState<T>; readonly empty: EmptyProps }
  | { readonly state: FilledAsyncState<T>; readonly empty?: never }
);

/** Renders the right view for each async state, so no screen forgets one. */
export function AsyncView<T>({
  state,
  loadingLabel,
  loading,
  fillsHeight = false,
  empty,
  children,
}: AsyncViewProps<T>) {
  switch (state.status) {
    case "loading":
      // One status announcement for the whole placeholder, not one per row.
      return (
        <div role="status" aria-label={loadingLabel}>
          {loading ?? <ListSkeleton rows={4} />}
        </div>
      );
    case "empty":
      // The props type pairs an empty state with `empty`, so this is never undefined here.
      return empty === undefined ? null : <Empty {...empty} />;
    case "error":
      return <Failure {...state} />;
    case "ready":
      return (
        <motion.div {...presets.fade} className={fillsHeight ? "h-full" : undefined}>
          {children(state.value)}
        </motion.div>
      );
  }
}
