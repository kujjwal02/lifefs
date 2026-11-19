import { Button } from "@lifefs/ui";
import { IconAlertTriangle, IconCloudOff, IconCloudUpload, IconRefresh } from "@tabler/icons-react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { elapsed, istClock } from "../format";
import {
  commands,
  type HuddleKey,
  type PauseCause,
  type RefusedUpload,
  type StuckUpload,
  type UploadFault,
} from "../gen/bindings";

/** How often the popover rereads the drainer. */
const REFRESH_MS = 5_000;
const USABLE_KEY: HuddleKey = { state: "usable" };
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

/** Shows when the huddle reader cannot use its secret file, so no huddle is recorded. */
function HuddleKeyNotice({ huddleKey }: { readonly huddleKey: HuddleKey }) {
  if (huddleKey.state === "usable") return null;
  return (
    <section
      role="alert"
      aria-label="Huddle capture off"
      className="flex flex-col items-start gap-1.5 border-b border-line px-3 pt-3 pb-2.5"
    >
      <h2 className="flex items-center gap-1.5 font-semibold">
        <IconAlertTriangle size={16} aria-hidden className="text-muted" />
        Huddle capture is off
      </h2>
      <p className="text-muted">
        lifefs cannot read its huddle key at {huddleKey.path}. Make the file yours with mode 600 (
        <code>chmod 600</code>), or remove it, then quit and reopen lifefs. Meet calls are not
        affected.
      </p>
    </section>
  );
}

function faultReason(fault: UploadFault): string {
  switch (fault) {
    case "invalid":
      return "the server called them invalid";
    case "conflict":
      return "the server holds different text under the same id";
    case "too_large":
      return "they are over the server's size limit";
  }
}

function refusedLines(count: number): string {
  return count === 1 ? "1 line" : `${String(count)} lines`;
}

/**
 * Lines the server refused for good. They never hold the lines behind them, so the call's other
 * lines upload; these stay on this Mac until the user sends them again.
 */
function RefusedNotice({ refused }: { readonly refused: readonly RefusedUpload[] }) {
  const client = useQueryClient();
  const total = refused.reduce((sum, group) => sum + group.rows, 0);
  if (total === 0) return null;
  const sendAgain = async () => {
    await commands.requeueRejectedUploads().catch(() => null);
    await client.invalidateQueries({ queryKey: OUTBOX_STATUS_KEY });
  };
  return (
    <section
      role="status"
      aria-label="Uploads refused"
      className="flex flex-col items-start gap-1.5 border-b border-line px-3 pt-3 pb-2.5"
    >
      <h2 className="flex items-center gap-1.5 font-semibold">
        <IconAlertTriangle size={16} aria-hidden className="text-muted" />
        {refusedLines(total)} refused
      </h2>
      <ul className="text-muted">
        {refused.map((group) => (
          <li key={group.fault}>
            {refusedLines(group.rows)}: {faultReason(group.fault)}. Oldest since{" "}
            {istClock(group.since)}.
          </li>
        ))}
      </ul>
      <p className="text-muted">They stay on this Mac. The lines behind them still upload.</p>
      <Button size="sm" variant="ghost" className="bg-tint" onClick={() => void sendAgain()}>
        <IconRefresh aria-hidden />
        Send again
      </Button>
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
  const refusedNotice = <RefusedNotice refused={status.data?.refused ?? []} />;
  const huddleKeyNotice = <HuddleKeyNotice huddleKey={status.data?.huddle_key ?? USABLE_KEY} />;
  if (drain?.state !== "paused")
    return (
      <>
        {huddleKeyNotice}
        <StuckNotice stuck={status.data?.stuck ?? []} readAtMs={status.dataUpdatedAt} />
        {refusedNotice}
      </>
    );
  const retry = async () => {
    // Rereads the token file and wakes the drainer at once.
    await commands.reconnectServer().catch(() => null);
    await client.invalidateQueries({ queryKey: OUTBOX_STATUS_KEY });
  };
  return (
    <>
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
      {refusedNotice}
      {huddleKeyNotice}
    </>
  );
}
