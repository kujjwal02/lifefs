// Which clock the meeting page plays on, and how a transcript line moves it.
import { useCallback, useState } from "react";
import type { PlayedMedia } from "../../gen/bindings";
import { atPosition, useNavigation } from "../view";
import { createPlayback } from "./playback";
import type { PlayerMedia } from "./player-media";

/** A meeting page plays the whole call unless a media link named one file. */
export const wholeCall: PlayedMedia = { file: "folder" };

/** The file on screen: the whole call, or one stem on its own clock. */
export type ShownClock = "call" | "stem";

/**
 * The page's two clocks. The transcript follows the call's clock. A stem is one segment on its
 * own clock, so its element gets a playback the transcript does not read, and while it plays the
 * transcript reads a clock that stands still, so it marks no line.
 */
export function useClocks(player: PlayerMedia) {
  const [callPlayback] = useState(() => createPlayback(0));
  const [stemPlayback] = useState(() => createPlayback(0));
  const [stillClock] = useState(() => createPlayback(-1));
  const { show } = useNavigation();
  const stemFolder =
    player.kind === "playable" && player.clock.kind === "stem" ? player.folderName : null;
  // A transcript line is on the call's clock, so while a stem plays it opens the whole call there.
  const seekLine = useCallback(
    (positionMs: number) => {
      if (stemFolder === null) {
        callPlayback.seek(positionMs);
        return;
      }
      show({ view: "call", folderName: stemFolder, media: wholeCall, at: atPosition(positionMs) });
    },
    [stemFolder, callPlayback, show],
  );
  const playWholeCall = useCallback(
    (folderName: string) => {
      show({ view: "call", folderName, media: wholeCall, at: atPosition(0) });
    },
    [show],
  );
  const shownClock: ShownClock = stemFolder === null ? "call" : "stem";
  return {
    shownClock,
    playerPlayback: stemFolder === null ? callPlayback : stemPlayback,
    transcriptPlayback: stemFolder === null ? callPlayback : stillClock,
    seekLine,
    playWholeCall,
  };
}
