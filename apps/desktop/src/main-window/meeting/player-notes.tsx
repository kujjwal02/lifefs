// The lines under a playing file: which stem plays, and whether its files leave this Mac.
import { Button } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { commands as appCommands } from "../../gen/bindings";
import { keptReasonText } from "../../media-kept";
import { type PlayedClock, sideWords } from "./played-file";
import type { PlayableLocalFiles } from "./player-media";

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

/** Says when the files on show are due to leave this Mac, or why the last removal kept them. */
export function RemovalNote({ localFiles }: { readonly localFiles: PlayableLocalFiles }) {
  switch (localFiles.local_files) {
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
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p className="text-caption text-muted">
            <span className="font-medium text-ink">Kept on this Mac:</span>{" "}
            {keptReasonText(localFiles.reason)}
          </p>
          {/* Outside the app there is no Settings window to open. */}
          {isTauri() ? (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                void appCommands.openSettings("sources");
              }}
            >
              Open Settings
            </Button>
          ) : null}
        </div>
      );
  }
}
