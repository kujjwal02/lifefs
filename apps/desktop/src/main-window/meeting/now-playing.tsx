import { IconButton, presets } from "@lifefs/ui";
import { IconPlayerPause, IconPlayerPlay } from "@tabler/icons-react";
import { motion } from "motion/react";
import type { ReactNode } from "react";
import { type Playback, type Run, usePositionMs, useRun } from "./playback";
import { clockOf } from "./transcript-turns";

/** The runs that show the pill: the media is under way. */
type UnderWay = Exclude<Run, "idle">;

// Its own component so a time update rerenders the clock alone, not the pill.
function PositionClock({
  playback,
  onOpenTranscript,
}: {
  readonly playback: Playback;
  readonly onOpenTranscript: () => void;
}) {
  const clock = clockOf(usePositionMs(playback));
  return (
    <button
      type="button"
      aria-label={`Open the transcript at ${clock}`}
      className="rounded-full px-1.5 font-mono tabular-nums text-ink hover:bg-tint-strong"
      onClick={onOpenTranscript}
    >
      {clock}
    </button>
  );
}

function RunToggle({ run, playback }: { readonly run: UnderWay; readonly playback: Playback }) {
  switch (run) {
    case "playing":
      return (
        <IconButton
          label="Pause"
          icon={<IconPlayerPause />}
          size="sm"
          variant="quiet"
          onClick={playback.pause}
        />
      );
    case "paused":
      return (
        <IconButton
          label="Play"
          icon={<IconPlayerPlay />}
          size="sm"
          variant="quiet"
          onClick={playback.resume}
        />
      );
  }
}

/**
 * The call's play state and position while its media is under way, so the owner can pause it
 * or go back to the transcript from another tab.
 */
export function NowPlaying({
  playback,
  onOpenTranscript,
}: {
  readonly playback: Playback;
  readonly onOpenTranscript: () => void;
}): ReactNode {
  const run = useRun(playback);
  switch (run) {
    case "idle":
      return null;
    case "playing":
    case "paused":
      return (
        <motion.div
          {...presets.fade}
          className="flex shrink-0 items-center gap-0.5 rounded-full bg-accent-soft pr-1 text-caption"
        >
          <RunToggle run={run} playback={playback} />
          <PositionClock playback={playback} onOpenTranscript={onOpenTranscript} />
        </motion.div>
      );
  }
}
