// Which file a recording that only Drive keeps streams, for `playerMediaOf`. Only a file on the
// call's clock streams: the page gives a stem its own clock only when it is `playable`, so a
// streamed stem would move the transcript on the wrong clock. A stem keeps the Drive notice.
import type { PlayedMedia } from "../../gen/bindings";
import type { DriveCopy, MediaFile, MediaManifest, MeetingDetail } from "../client/schema";
import { playedFile } from "./played-file";
import type { DriveFallback, PlayerMedia, Streamed } from "./player-media";

/** A captured call the purge took off this Mac, which the Drive archive keeps. */
export function streamedArchive(
  meeting: MeetingDetail,
  manifest: MediaManifest,
  played: PlayedMedia,
  fallback: DriveFallback,
): PlayerMedia {
  const choice = playedFile(manifest, played);
  switch (choice.kind) {
    case "recording_empty":
      return { kind: "absent", reason: "The recording has no file to play." };
    case "link_missing":
      // Play the whole call opens the call folder, so with none the Drive notice stays.
      return meeting.call_folder === null
        ? fallback
        : { kind: "link_file_missing", reason: choice.reason, folderName: meeting.call_folder };
    case "found":
      switch (choice.clock.kind) {
        case "stem":
          return fallback;
        case "call":
          return streamed(meeting, choice.file, fallback);
      }
  }
}

/** A recording meeting-capture removed from this Mac after its upload to Drive. */
export function streamedImport(
  meeting: MeetingDetail,
  copies: readonly DriveCopy[],
  played: PlayedMedia,
  fallback: DriveFallback,
): PlayerMedia {
  const choice = playedFile({ files: copies.map((copy) => copy.file) }, played);
  // mc keeps no mixed audio, so with no video Drive has no one file that plays the whole call.
  if (choice.kind !== "found" || choice.clock.kind === "stem") return fallback;
  return streamed(meeting, choice.file, fallback);
}

function streamed(meeting: MeetingDetail, file: MediaFile, fallback: DriveFallback): Streamed {
  const target = { meetingId: meeting.id, relativePath: file.relative_path };
  return { kind: "streamed", source: "drive", target, file, clock: { kind: "call" }, fallback };
}
