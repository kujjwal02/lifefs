import { Button } from "@lifefs/ui";
import { IconCloudOff, IconRefresh } from "@tabler/icons-react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { commands, type PauseCause } from "../gen/bindings";

/** How often the popover rereads the drainer. */
const REFRESH_MS = 5_000;
const OUTBOX_STATUS_KEY = ["outbox", "status"] as const;

function pauseReason(cause: PauseCause): string {
  switch (cause) {
    case "no_token":
      return "This Mac has no device token file at ~/.config/lifefs/device.token.";
    case "token_file_exposed":
      return "The device token file is readable by other users. Run chmod 600 on ~/.config/lifefs/device.token, or on the file LIFEFS_DEVICE_TOKEN_FILE names.";
    case "token_refused":
      return "The server refused this Mac's device token.";
    case "not_lifefs":
      return "The server address does not answer as lifefs. Check LIFEFS_SERVER_URL and the server version.";
  }
}

function waitingLines(pending: number): string {
  return pending === 1 ? "1 line waits on this Mac." : `${String(pending)} lines wait on this Mac.`;
}

/** Shows when the drainer paused on a setup fault. Lines stay on this Mac until it is fixed. */
export function UploadsNotice() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: OUTBOX_STATUS_KEY,
    queryFn: () => commands.outboxStatus(),
    refetchInterval: REFRESH_MS,
    enabled: isTauri(),
  });
  const drain = status.data?.drain;
  if (drain?.state !== "paused") return null;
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
