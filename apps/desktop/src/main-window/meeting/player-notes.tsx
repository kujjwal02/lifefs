// The lines under a playing file: which stem plays, and whether its files are due for removal.
import { Button } from "@lifefs/ui";
import { type PlayedClock, sideWords } from "./played-file";

/** Says which stem plays and offers the whole call, whose clock the transcript follows. */
export function StemNote({
  clock,
  onPlayWholeCall,
}: {
  readonly clock: PlayedClock;
  readonly onPlayWholeCall: () => void;
}) {
  switch (clock.kind) {
    case "call":
      return null;
    case "stem":
      return (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p className="text-caption text-muted">
            Playing segment {clock.segment} of {sideWords(clock.side)}, as the link asked. The
            transcript does not follow a single segment.
          </p>
          <Button size="sm" variant="ghost" onClick={onPlayWholeCall}>
            Play the whole call
          </Button>
        </div>
      );
  }
}

/** A playable file is on this Mac, maybe marked for removal; a deleted one does not play. */
export type PlayableLocalFiles = "on_disk" | "delete_due" | "kept";

export function RemovalNote({ localFiles }: { readonly localFiles: PlayableLocalFiles }) {
  switch (localFiles) {
    case "on_disk":
      return null;
    case "delete_due":
      return (
        <p className="text-caption text-muted">
          These files are marked for removal from this Mac. The Drive archive keeps a copy.
        </p>
      );
    case "kept":
      return (
        <p className="text-caption text-muted">
          Kept on this Mac: the last removal check did not delete these files. The next check tries
          again.
        </p>
      );
  }
}
