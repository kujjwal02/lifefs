// Which clock the meeting page plays on, and how a transcript line moves it.
import { useCallback, useMemo, useState } from "react";
import type { PlayedMedia } from "../../gen/bindings";
import { atPosition, type MainView, type MeetingAt, useNavigation } from "../view";
import { createPlayback } from "./playback";
import type { PlayerMedia } from "./player-media";

/** A meeting page plays the whole call unless a media link named one file. */
export const wholeCall: PlayedMedia = { file: "folder" };

/** The file on screen: the whole call, or one stem of the call in `folderName` on its own clock. */
export type ShownClock =
  | { readonly kind: "call" }
  | { readonly kind: "stem"; readonly folderName: string };

/**
 * The whole call of a stem's folder at `at`. A stem page is a call view of the same folder, so
 * the page stays mounted and plays from `at` as a later opening does.
 */
export function wholeCallView(folderName: string, at: MeetingAt): MainView {
  return { view: "call", folderName, media: wholeCall, at };
}

const onCall: ShownClock = { kind: "call" };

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
      show(wholeCallView(stemFolder, atPosition(positionMs)));
    },
    [stemFolder, callPlayback, show],
  );
  const playWholeCall = useCallback(
    (folderName: string) => {
      show(wholeCallView(folderName, atPosition(0)));
    },
    [show],
  );
  // One object per stem, so the page's handlers that read it keep their identity.
  const shownClock = useMemo(
    (): ShownClock => (stemFolder === null ? onCall : { kind: "stem", folderName: stemFolder }),
    [stemFolder],
  );
  return {
    shownClock,
    playerPlayback: stemFolder === null ? callPlayback : stemPlayback,
    transcriptPlayback: stemFolder === null ? callPlayback : stillClock,
    seekLine,
    playWholeCall,
  };
}
