import { Button } from "@lifefs/ui";
import { IconCopy, IconFolderDown, IconRefresh } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import type { JobView } from "../server/inspector-schema";
import { type useRetryJob, useServerApi } from "../server/queries";
import { snapshotText } from "./bundle";
import { journeyText } from "./journey-text";
import { useShownTimes } from "../shell/shown-zone";

interface Run {
  readonly status: "idle" | "pending" | "success" | "error";
  readonly submittedAt: number;
  readonly error: unknown;
}

/** The line for the button pressed last: its failure, or what it did. */
function lastRunLine(runs: readonly (readonly [Run, string])[]): string {
  const [latest] = runs
    .filter(([run]) => run.status !== "idle")
    .toSorted(([first], [second]) => second.submittedAt - first.submittedAt);
  if (latest === undefined) return "";
  const [run, done] = latest;
  switch (run.status) {
    case "error":
      return failureMessage(run.error);
    case "success":
      return done;
    case "idle":
    case "pending":
      return "";
  }
}

/** Dump bundle writes the debug bundle; Copy journey puts a subject's journey on the clipboard. */
function useBarRequests() {
  const times = useShownTimes();
  const api = useServerApi();
  const dump = useMutation({
    mutationFn: async () => commands.writeDebugBundle(await snapshotText(api)),
  });
  const copy = useMutation({
    mutationFn: async (subject: string) => {
      const journey = await api.journey({ subject });
      await navigator.clipboard.writeText(journeyText(journey, times));
    },
  });
  return { dump, copy };
}

/**
 * The inspector's three buttons. Dump bundle writes the snapshot folder and opens it. Copy
 * journey puts `debug journey` text on the clipboard for `journeySubject`. Retry job moves the
 * selected failed job to queued.
 */
export function ActionBar({
  journeySubject,
  failedJob,
  retry,
}: {
  /** A call id or a meeting id, or null when nothing is selected that has a journey. */
  readonly journeySubject: string | null;
  /** The selected job when it has failed; only a failed job takes a retry. */
  readonly failedJob: JobView | null;
  /** Shared with the Retry buttons in the job rows, so one line reports either. */
  readonly retry: ReturnType<typeof useRetryJob>;
}) {
  const { dump, copy } = useBarRequests();
  const line = lastRunLine([
    [retry, "Job queued again."],
    [copy, "Journey copied."],
    [dump, "Bundle written and opened."],
  ]);
  return (
    <footer className="flex items-center gap-2 border-t border-line bg-surface px-6 py-3">
      <p role="status" className="min-w-0 flex-1 truncate text-caption text-muted">
        {line}
      </p>
      <Button
        isPending={dump.isPending}
        onClick={() => {
          dump.mutate();
        }}
      >
        <IconFolderDown aria-hidden />
        Dump bundle
      </Button>
      <Button
        disabled={journeySubject === null}
        isPending={copy.isPending}
        onClick={() => {
          if (journeySubject !== null) copy.mutate(journeySubject);
        }}
      >
        <IconCopy aria-hidden />
        Copy journey
      </Button>
      <Button
        variant="primary"
        disabled={failedJob === null}
        isPending={retry.isPending}
        onClick={() => {
          if (failedJob !== null) retry.mutate(String(failedJob.id));
        }}
      >
        <IconRefresh aria-hidden />
        Retry job
      </Button>
    </footer>
  );
}
