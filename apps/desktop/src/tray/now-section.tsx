import { Badge, presets } from "@lifefs/ui";
import { IconPlayerStopFilled } from "@tabler/icons-react";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { elapsed } from "../format";
import { failureMessage } from "../server/api";
import { useLiveCalls, useStopCall } from "../server/queries";
import type { LiveCall } from "../server/schema";
import { sourceName } from "../sources";
import { TrayQuiet, TrayReadError, TrayRow, TraySection, TraySkeleton } from "./parts";

/** The time now, updated every 15 s, so the call length stays current while the popover is open. */
function useClockMs(): number {
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => {
      setNowMs(Date.now());
    }, 15_000);
    return () => {
      clearInterval(timer);
    };
  }, []);
  return nowMs;
}

function callState(call: LiveCall): string {
  switch (call.status.state) {
    case "detected":
      return "Waiting for captions";
    case "recording":
      return `${call.observation_count.toLocaleString("en-IN")} lines`;
    case "paused":
      return "Paused";
  }
}

function LiveCallRows({ call }: { readonly call: LiveCall }) {
  const nowMs = useClockMs();
  const stop = useStopCall();
  return (
    <motion.div {...presets.fade} className="flex flex-col">
      <TrayRow
        name={
          <span className="flex min-w-0 items-center gap-2">
            <Badge tone="recording">Live</Badge>
            <span className="truncate font-medium">{call.title ?? "Untitled call"}</span>
          </span>
        }
        state={
          <span className="font-mono text-caption text-muted">
            {elapsed(call.started_at, nowMs)}
          </span>
        }
      />
      <TrayRow
        name={
          <span className="text-muted">
            {sourceName(call.source)} · {callState(call)}
          </span>
        }
        state={
          <button
            type="button"
            disabled={stop.isPending}
            onClick={() => {
              stop.mutate(call);
            }}
            // White on the record red is under 4.5:1, so the button uses the record ink on its tint.
            className="inline-flex h-6.5 items-center gap-1.5 rounded-sm bg-rec-soft px-2.5 text-caption font-semibold text-rec-ink transition-[transform,background-color] duration-(--duration-press) ease-out hover:bg-rec/25 active:scale-[0.97] disabled:opacity-60 motion-reduce:active:scale-100"
          >
            <IconPlayerStopFilled size={11} aria-hidden className="text-rec" />
            {stop.isPending ? "Stopping…" : "Stop"}
          </button>
        }
      />
      {stop.isError ? (
        <p role="alert" className="pb-1 text-caption text-danger">
          {failureMessage(stop.error)}
        </p>
      ) : null}
    </motion.div>
  );
}

/** The live call with its Stop button, or a quiet line when there is none. */
export function NowSection() {
  const calls = useLiveCalls();
  const call = calls.data?.[0];
  return (
    <TraySection title="Now">
      <TrayReadError query={calls} />
      {calls.isPending ? (
        <TraySkeleton rows={2} label="Loading the live call" />
      ) : calls.isError ? null : (
        <AnimatePresence mode="wait" initial={false}>
          {call === undefined ? (
            <motion.div key="idle" {...presets.fade}>
              <TrayQuiet>No call right now. lifefs records the next one on its own.</TrayQuiet>
            </motion.div>
          ) : (
            <LiveCallRows key={call.id} call={call} />
          )}
        </AnimatePresence>
      )}
    </TraySection>
  );
}
