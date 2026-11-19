import { Button } from "@lifefs/ui";
import { IconCloudOff, IconCloudUpload, IconRefresh } from "@tabler/icons-react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { elapsed, istClock } from "../format";
import { commands, type PauseCause, type StuckUpload } from "../gen/bindings";

/** How often the popover rereads the drainer. */
const REFRESH_MS = 5_000;
const OUTBOX_STATUS_KEY = ["outbox", "status"] as const;

function pauseReason(cause: PauseCause): string {
  switch (cause) {
    case "no_token":
      return "This Mac has no device token file at ~/.config/lifefs/device.token.";
    case "token_file_exposed":
      return "The device token file is readable by other users or owned by another user. Make it yours with mode 600: chmod 600 ~/.config/lifefs/device.token.";
    case "token_refused":
      return "The server refused this Mac's device token.";
    case "not_lifefs":
      return "The server address does not answer as lifefs. Check LIFEFS_SERVER_URL and the server version.";
  }
}

function waitingLines(pending: number): string {
  return pending === 1 ? "1 line waits on this Mac." : `${String(pending)} lines wait on this Mac.`;
}

/** "1 call" or "3 calls": each stuck session is one call's lines. */
function stuckCalls(count: number): string {
  return count === 1 ? "1 call" : `${String(count)} calls`;
}

/**
 * Sessions whose oldest line the server keeps failing on. lifefs retries them; this keeps it
 * visible. The wait is measured at `readAtMs`, when the drainer was last read, so render stays pure
 * and the figure moves with each 5 s reread.
 */
function StuckNotice({
  stuck,
  readAtMs,
}: {
  readonly stuck: readonly StuckUpload[];
  readonly readAtMs: number;
}) {
  const lines = stuck.reduce((sum, session) => sum + session.waiting_rows, 0);
  // The list is oldest first.
  const oldest = stuck[0]?.waiting_since;
  if (oldest === undefined) return null;
  return (
    <section
      role="status"
      aria-label="Uploads stuck"
      className="flex flex-col items-start gap-1.5 border-b border-line px-3 pt-3 pb-2.5"
    >
      <h2 className="flex items-center gap-1.5 font-semibold">
        <IconCloudUpload size={16} aria-hidden className="text-muted" />
        Uploads retrying
      </h2>
      <p className="text-muted">
        The server fails on a line from {stuckCalls(stuck.length)}. {waitingLines(lines)} The oldest
        has waited {elapsed(oldest, readAtMs)}, since {istClock(oldest)}. lifefs keeps retrying;
        other calls still upload.
      </p>
    </section>
  );
}

/**
 * Shows when the drainer paused on a setup fault, or when calls wait behind a line the server
 * keeps failing on. Lines stay on this Mac until they upload.
 */
export function UploadsNotice() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: OUTBOX_STATUS_KEY,
    queryFn: () => commands.outboxStatus(),
    refetchInterval: REFRESH_MS,
    enabled: isTauri(),
  });
  const drain = status.data?.drain;
  if (drain?.state !== "paused")
    return <StuckNotice stuck={status.data?.stuck ?? []} readAtMs={status.dataUpdatedAt} />;
  const retry = async () => {
    // Rereads the token file and wakes the drainer at once.
    await commands.reconnectServer().catch(() => null);
    await client.invalidateQueries({ queryKey: OUTBOX_STATUS_KEY });
  };
  return (
    <section
      role="alert"
      aria-label="Uploads paused"
      className="flex flex-col items-start gap-1.5 border-b border-line px-3 pt-3 pb-2.5"
    >
      <h2 className="flex items-center gap-1.5 font-semibold">
        <IconCloudOff size={16} aria-hidden className="text-muted" />
        Uploads paused
      </h2>
      <p className="text-muted">
        {pauseReason(drain.cause)} {waitingLines(status.data?.pending ?? 0)}
      </p>
      <Button size="sm" variant="ghost" className="bg-tint" onClick={() => void retry()}>
        <IconRefresh aria-hidden />
        Try again
      </Button>
    </section>
  );
}
