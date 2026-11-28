import { Badge, Notice, RowList, Section } from "@lifefs/ui";
import type { ReactNode } from "react";
import { useClockMs } from "../../clock";
import { elapsed } from "../../format";
import { useShownTimes } from "../../shell/shown-zone";
import { failureMessage } from "../../server/api";
import { useLiveCalls } from "../../server/queries";
import type { LiveCall } from "../../server/schema";

// Elapsed time counts whole minutes, so a 15 s tick keeps it at most 15 s behind.
const CALL_CLOCK_TICK_MS = 15_000;

function LiveStatus({ call }: { readonly call: LiveCall }): ReactNode {
  switch (call.status.state) {
    case "detected":
      return <Badge tone="info">Call detected</Badge>;
    case "recording":
      return <Badge tone="recording">Recording</Badge>;
    case "paused":
      return <Badge tone="warning">Paused</Badge>;
  }
}

function LiveCallRow({ call, nowMs }: { readonly call: LiveCall; readonly nowMs: number }) {
  const times = useShownTimes();
  return (
    <li className="flex min-h-12 items-center gap-3 px-3 py-2">
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="truncate text-body font-medium text-ink">
          {call.title ?? "Call in progress"}
        </span>
        <span className="truncate text-caption text-muted tabular-nums">
          Since {times.clock(call.started_at)} · {elapsed(call.started_at, nowMs)}
        </span>
      </span>
      <LiveStatus call={call} />
    </li>
  );
}

/**
 * The calls lifefs hears now. It renders nothing while there is none, so Today stays quiet
 * between calls; a failed read still shows, because a missing live row would look like no call.
 */
export function LiveCallRows(): ReactNode {
  const liveCalls = useLiveCalls();
  const nowMs = useClockMs(CALL_CLOCK_TICK_MS);
  if (liveCalls.isError) {
    return (
      <Notice tone="danger">Live calls did not load. {failureMessage(liveCalls.error)}</Notice>
    );
  }
  const calls = liveCalls.data ?? [];
  if (calls.length === 0) return null;
  return (
    <Section title="Live now">
      <RowList label="Live calls">
        {calls.map((call) => (
          <LiveCallRow key={call.id} call={call} nowMs={nowMs} />
        ))}
      </RowList>
    </Section>
  );
}
