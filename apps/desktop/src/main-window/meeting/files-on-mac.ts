// What the player shows while a recording's files are still on this Mac.
import type { PlayedMedia } from "../../gen/bindings";
import type { CallMedia, KeptFragments, MeetingDetail } from "../client/schema";
import { mediaUrl } from "../media";
import { playedFile } from "./played-file";
import type { PlayableLocalFiles, PlayerMedia } from "./player-media";
import type { Removal } from "./removal";

const outsideApp = "This page runs outside the lifefs app, so it cannot open call files.";

export const notListed = "The recording's files are not listed for this Mac yet.";

/** The files are still on this Mac: the player plays the one the page asked for. */
export function fromFilesOnMac(
  meeting: MeetingDetail,
  manifest: CallMedia["manifest"],
  localFiles: PlayableLocalFiles,
  keptFragments: KeptFragments,
  removal: Removal,
  played: PlayedMedia,
): PlayerMedia {
  const choice = playedFile(manifest, played);
  if (meeting.call_folder === null) return { kind: "absent", reason: notListed };
  switch (choice.kind) {
    case "recording_empty":
      return { kind: "absent", reason: "The recording has no file to play." };
    case "link_missing":
      return { kind: "link_file_missing", reason: choice.reason, folderName: meeting.call_folder };
    case "found":
      break;
  }
  const source = mediaUrl(meeting.call_folder, choice.file.relative_path);
  if (source === null) return { kind: "absent", reason: outsideApp };
  return {
    kind: "playable",
    source,
    folderName: meeting.call_folder,
    file: choice.file,
    clock: choice.clock,
    localFiles,
    keptFragments,
    removal,
  };
}
